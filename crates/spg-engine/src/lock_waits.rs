//! 9.2.0 — who is waiting for whom, as other connections see it.
//!
//! A statement that must wait for a lock does not park inside the engine:
//! it answers `LockWouldBlock` and its host runs it again once the lock
//! may be free. Between those tries nothing in the engine said it was
//! waiting — an autocommit statement records no wait-for edge, since it
//! holds nothing that could close a cycle — so `pg_locks` listed no lock
//! that was not granted and `pg_blocking_pids` answered NULL. Measured
//! against PostgreSQL 18 with session A holding a row in an open
//! transaction and session B updating it: PostgreSQL lists B's
//! `transactionid` lock as not granted, with a `waitstart`, and
//! `pg_blocking_pids(B)` is `{A}`; SPG listed nothing.
//!
//! Here a statement that is about to wait notes, for its session, the
//! transactions it waits for and since when; the note goes when the
//! statement ends, stops waiting, or its session ends. A table-lock wait
//! needs no note: the lock table keeps the request, the session that
//! made it, and when it began to wait.

extern crate alloc;

use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use spg_storage::row_header::{RelId, RowId};

use crate::locks::LockMode;
use crate::shared::Shared;

/// A session's statement that is waiting.
#[derive(Debug, Clone, Default)]
pub(crate) struct Wait {
    /// The writer versions (transactions) it waits for to end.
    pub(crate) on: Vec<u64>,
    /// The row it waits to lock, in the strength it asked for: PostgreSQL
    /// lists that as a `tuple` lock the WAITER holds, keeping its place.
    pub(crate) row: Option<(RelId, RowId, LockMode)>,
    /// Its own writer version, when it has one.
    pub(crate) own: Option<u64>,
    /// When it began to wait, if the host keeps a clock.
    pub(crate) since_us: Option<i64>,
}

impl crate::Engine {
    /// The server's shared state as this handle observes it: its own, or,
    /// for the engine a catalog query runs in, the one it was made from.
    pub(crate) fn observed_shared(&self) -> &Shared {
        self.observed.as_deref().unwrap_or(&self.shared)
    }

    /// The calling statement is about to wait for the transactions
    /// writing under `on` (empty when a deadlock check named another
    /// victim and so did not say whom), for `row` when it waits to lock
    /// one.
    pub(crate) fn note_wait(&self, on: &[u64], row: Option<(RelId, RowId, LockMode)>) {
        let own = self
            .current_tx
            .and_then(|tx| self.tx_writer_versions.get(&tx).copied())
            .or(self.stmt_writer_version);
        self.note_wait_as(on, row, own);
    }

    /// [`Self::note_wait`] for a locking read, which (as in PostgreSQL)
    /// has no transaction id of its own until it has locked a row.
    pub(crate) fn note_locking_read_wait(&self, on: &[u64], row: Option<(RelId, RowId, LockMode)>) {
        self.note_wait_as(on, row, None);
    }

    fn note_wait_as(&self, on: &[u64], row: Option<(RelId, RowId, LockMode)>, own: Option<u64>) {
        let session = self.session_id();
        let now = self.clock.map(|c| c());
        let mut waits = self.shared.waits.lock();
        let w = waits.entry(session).or_insert_with(|| Wait {
            since_us: now,
            ..Wait::default()
        });
        for v in on {
            if !w.on.contains(v) {
                w.on.push(*v);
            }
        }
        if row.is_some() {
            w.row = row;
        }
        w.own = own;
        self.shared.waits_len.store(waits.len(), Ordering::Release);
    }

    /// The calling statement is not waiting (any more).
    pub(crate) fn clear_wait_note(&self) {
        let session = self.session_id();
        if self.shared.waits_len.load(Ordering::Acquire) == 0 {
            return;
        }
        let mut waits = self.shared.waits.lock();
        waits.remove(&session);
        self.shared.waits_len.store(waits.len(), Ordering::Release);
    }

    /// Session `session` is gone.
    pub(crate) fn clear_wait_note_of(&self, session: u32) {
        let mut waits = self.shared.waits.lock();
        waits.remove(&session);
        self.shared.waits_len.store(waits.len(), Ordering::Release);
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
        let versions = shared.tx_versions.lock();
        for v in on {
            if let Some(&owner) = versions.active.get(&v)
                && owner != pid
                && !out.contains(&owner)
            {
                out.push(owner);
            }
        }
        out
    }
}
