//! 9.2.0 — who is waiting for whom, as other connections see it, and
//! what a waiting statement holds while it waits.
//!
//! A statement that must wait for a lock does not park inside the engine:
//! it answers `LockWouldBlock` and its host runs it again once the lock
//! may be free. Between those tries nothing in the engine said it was
//! waiting — an autocommit statement recorded no wait-for edge — so
//! `pg_locks` listed no lock that was not granted and `pg_blocking_pids`
//! answered NULL. Measured against PostgreSQL 18 with session A holding a
//! row in an open transaction and session B updating it: PostgreSQL lists
//! B's `transactionid` lock as not granted, with a `waitstart`, and
//! `pg_blocking_pids(B)` is `{A}`; SPG listed nothing.
//!
//! Here a statement that is about to wait notes, for its session, the
//! transactions it waits for and since when; the note goes when the
//! statement ends, stops waiting, or its session ends. A table-lock wait
//! needs no note: the lock table keeps the request, the session that
//! made it, and when it began to wait.
//!
//! While it waits, an autocommit statement also keeps the locks it took,
//! as PostgreSQL's does. It released them between tries, so a DDL that
//! came later ran first: with A holding a row and B waiting for it,
//! `ALTER TABLE t DROP COLUMN v` from C went ahead of B, and B then
//! failed with `column "v" does not exist` where PostgreSQL runs B and
//! then C. Its locks and its wait-for edges are held under one identity
//! for all its tries — the writer version of the try that first waited —
//! so a cycle through them is seen: A, still in its transaction, altering
//! the table B waits on is a deadlock, and B, the younger, gives way, as
//! it does in PostgreSQL. The rows each try writes are still stamped with
//! a version of their own.

extern crate alloc;

#[cfg(feature = "std")]
pub mod mysql;

use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use spg_sql::ast::TableLockMode;
use spg_storage::row_header::{RelId, RowId};

use crate::locks::{LockMode, WaitPolicy};
use crate::shared::Shared;

static RELEASES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Moves on each time a lock, a claim or an advisory hold is given up, or
/// a wait-for cycle names a victim: a host that parks a waiting statement
/// runs it again once this differs from what it read before the try.
#[must_use]
pub fn lock_release_epoch() -> u64 {
    RELEASES.load(Ordering::SeqCst)
}

/// Something a statement may be waiting for ended; called after the change.
pub(crate) fn note_release() {
    RELEASES.fetch_add(1, Ordering::SeqCst);
}

/// [`note_release`] when something was given up: a statement that ends
/// holding nothing must not send every waiter to run again.
pub(crate) fn note_release_if(freed: bool) {
    if freed {
        note_release();
    }
}

/// A session's statement that is waiting.
#[derive(Debug, Clone)]
pub(crate) struct Wait {
    /// The writer versions (transactions) it waits for to end.
    pub(crate) on: Vec<u64>,
    /// The row it waits to lock, in the strength it asked for: PostgreSQL
    /// lists that as a `tuple` lock the WAITER holds, keeping its place.
    pub(crate) row: Option<(RelId, RowId, LockMode)>,
    /// The transaction id it shows, when it has one: a writer has; a
    /// locking read, as in PostgreSQL, has none until it locked a row.
    pub(crate) own: Option<u64>,
    /// The identity it holds and waits for locks under, for all its tries.
    pub(crate) node: u64,
    /// When it began to wait, if the host keeps a clock.
    pub(crate) since_us: Option<i64>,
    /// The CONTEXT a failed wait for its row is reported with.
    pub(crate) context: Option<alloc::string::String>,
}

impl crate::Engine {
    /// The server's shared state as this handle observes it: its own, or,
    /// for the engine a catalog query runs in, the one it was made from.
    pub(crate) fn observed_shared(&self) -> &Shared {
        self.observed.as_ref().map_or(&self.shared, |(s, _)| s)
    }

    /// The session a catalog query's engine answers for: the one that asked.
    pub(crate) fn observed_session(&self) -> u32 {
        self.observed
            .as_ref()
            .map_or_else(|| self.session_id(), |(_, id)| *id)
    }

    /// The identity the calling statement takes locks under, given the
    /// writer version it would use: inside a transaction, that version;
    /// outside one, the identity of the try that first waited, if one did.
    pub(crate) fn lock_identity(&self, version: u64) -> u64 {
        if self.locks_in_tx() {
            return version;
        }
        self.wait_node().unwrap_or(version)
    }

    fn wait_node(&self) -> Option<u64> {
        if self.shared.waits_len.load(Ordering::Acquire) == 0 {
            return None;
        }
        self.shared
            .waits
            .lock()
            .get(&self.session_id())
            .map(|w| w.node)
    }

    /// Is the calling session's statement one that waited and runs again?
    pub(crate) fn statement_waits(&self) -> bool {
        self.wait_node().is_some()
    }

    /// A writer, locking under `node`, is about to wait for the
    /// transactions writing under `on` (empty when a deadlock check named
    /// another victim and so did not say whom), for `row` when it waits to
    /// lock one.
    pub(crate) fn note_wait(&self, on: &[u64], row: Option<(RelId, RowId, LockMode)>, node: u64) {
        self.note_wait_as(on, row, Some(node), node, TableLockMode::RowExclusive);
    }

    /// [`Self::note_wait`] for a locking read.
    pub(crate) fn note_locking_read_wait(
        &self,
        on: &[u64],
        row: Option<(RelId, RowId, LockMode)>,
        node: u64,
    ) {
        self.note_wait_as(on, row, None, node, TableLockMode::RowShare);
    }

    fn note_wait_as(
        &self,
        on: &[u64],
        row: Option<(RelId, RowId, LockMode)>,
        own: Option<u64>,
        node: u64,
        table_mode: TableLockMode,
    ) {
        let session = self.session_id();
        self.shared.locks.lock().rekey_holds(session, node);
        let in_tx = self.locks_in_tx();
        // Outside a transaction, the table it waits in is locked first, for
        // the rest of the statement (its next try takes the others): once
        // it is seen waiting, a DDL on that table must queue behind it
        if !in_tx {
            let wants = core::mem::take(&mut *self.stmt_table_wants.lock());
            let rels = self.resolve_table_targets(wants);
            let mut locks = self.shared.locks.lock();
            for (rel, _, mode) in rels {
                let _ = locks.acquire_relation(rel, mode, session, node, WaitPolicy::Wait);
            }
            if let Some((rel, _, _)) = row {
                let _ = locks.acquire_relation(rel, table_mode, session, node, WaitPolicy::Wait);
            }
            self.shared
                .rel_strong
                .store(locks.strong_relation_locks(), Ordering::Release);
        }
        let now = self.clock.map(|c| c());
        let locking = matches!(table_mode, TableLockMode::RowShare);
        let context = row.and_then(|(rel, rid, mode)| {
            self.row_wait_context(rel, rid, crate::lock_context::verb(mode, locking))
        });
        {
            let mut waits = self.shared.waits.lock();
            let w = waits.entry(session).or_insert_with(|| Wait {
                on: Vec::new(),
                row: None,
                own: None,
                node,
                since_us: now,
                context: None,
            });
            for v in on {
                if !w.on.contains(v) {
                    w.on.push(*v);
                }
            }
            if row.is_some() {
                w.row = row;
                w.context = context;
            }
            w.own = own.filter(|_| !in_tx).map(|_| w.node);
            self.shared.waits_len.store(waits.len(), Ordering::Release);
        }
    }

    /// The calling top-level statement has ended, other than by waiting:
    /// what it noted goes, and, outside a transaction, what it held while
    /// it waited.
    pub(crate) fn end_waiting_statement(&self) {
        if self.shared.waits_len.load(Ordering::Acquire) == 0 {
            return;
        }
        let session = self.session_id();
        let gone = {
            let mut waits = self.shared.waits.lock();
            let gone = waits.remove(&session);
            self.shared.waits_len.store(waits.len(), Ordering::Release);
            gone
        };
        if let Some(w) = gone
            && self.own_open_tx().is_none()
            && self.part_of.is_none()
        {
            let mut locks = self.shared.locks.lock();
            locks.release_all(w.node);
            if let Some(v) = self.stmt_writer_version {
                locks.release_all(v);
            }
            drop(locks);
            self.release_session_table_locks();
        }
    }

    /// Session `session` is gone.
    pub(crate) fn clear_wait_note_of(&self, session: u32) {
        let gone = {
            let mut waits = self.shared.waits.lock();
            let gone = waits.remove(&session);
            self.shared.waits_len.store(waits.len(), Ordering::Release);
            gone
        };
        if let Some(w) = gone {
            self.shared.locks.lock().release_all(w.node);
        }
    }

    /// The session whose transaction or waiting statement holds `v`.
    pub(crate) fn holder_of(shared: &Shared, v: u64) -> Option<u32> {
        if let Some(&owner) = shared.tx_versions.lock().active.get(&v) {
            return Some(owner);
        }
        shared
            .waits
            .lock()
            .iter()
            .find(|(_, w)| w.node == v)
            .map(|(s, _)| *s)
    }

    /// `pg_blocking_pids(pid)`: the sessions whose transactions `pid`
    /// waits for, and those ahead of it for a table it asked to lock.
    pub(crate) fn blocking_pids(&self, pid: u32) -> Vec<u32> {
        let shared = self.observed_shared();
        let on = shared
            .waits
            .lock()
            .get(&pid)
            .map(|w| w.on.clone())
            .unwrap_or_default();
        let mut out = shared.locks.lock().relation_blockers_of(pid);
        for v in on {
            if let Some(owner) = Self::holder_of(shared, v)
                && owner != pid
                && !out.contains(&owner)
            {
                out.push(owner);
            }
        }
        out
    }
}
