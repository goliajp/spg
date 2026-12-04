//! 9.2.0 — the rows a READ COMMITTED statement re-checks after it waited.
//!
//! A write (or a locking read) that meets a row another transaction is
//! changing waits for that transaction and then runs again under a new
//! snapshot. Run again as it was, it saw rows its first run could not see:
//! measured against PostgreSQL 18 with session A inserting row 1 and
//! updating row 0 in an open transaction, and session B running
//! `UPDATE t SET v = v + 100` meanwhile, PostgreSQL ends `0:105 1:1` and SPG
//! ended `0:105 1:101` — B also changed the row A inserted. The same for
//! `DELETE` and `SELECT … FOR UPDATE`, with or without a WHERE.
//!
//! PostgreSQL re-checks only the rows the statement's own snapshot
//! matched: each one another transaction changed is taken at its newest
//! version and tested again; a row the snapshot never saw is not a
//! candidate. Here the first run notes the RowIds of the row versions it
//! matched, and a run after the wait keeps only those versions and the
//! ones UPDATEs replaced them with (`RowHeader::next`), tested by the same
//! WHERE. A row the other transaction deleted has no newer version, so a
//! row it then inserted with the same key is not taken for it: measured
//! with A deleting and re-inserting key 0, PostgreSQL ends `UPDATE 1`,
//! `0:50 2:102`, and keys alone gave `UPDATE 2`, `0:150 2:102`.
//!
//! What a statement noted belongs to its session, and within it to the
//! transaction block it runs in: the engine is shared, and another
//! statement runs between the wait and the run after it. Not to the
//! transaction id alone — a host gives an autocommit statement a fresh
//! one on every try.

extern crate alloc;

use alloc::string::String;

use spg_storage::Table;
use spg_storage::row_header::{NewerVersion, RowId};

use crate::EngineError;

/// Whose statement noted the rows: its session, and the transaction block
/// it runs in (`None` outside one).
pub(crate) type EpqOwner = (u32, Option<crate::TxId>);

/// The row versions the first run of this statement matched, on one table.
#[derive(Debug)]
pub(crate) struct EpqRows {
    table: String,
    rows: hashbrown::HashSet<RowId>,
}

impl EpqRows {
    /// Keep the candidates of `table` that are a version the first run
    /// matched, or one an UPDATE replaced such a version with.
    pub(crate) fn retain<T>(
        &self,
        table: &Table,
        candidates: &mut alloc::vec::Vec<T>,
        pos: impl Fn(&T) -> usize,
    ) {
        if self.table != table.schema().name {
            return;
        }
        let links: hashbrown::HashMap<RowId, NewerVersion> = table.update_links().collect();
        let mut kept = self.rows.clone();
        for &rid in &self.rows {
            let mut at = rid;
            while let Some(&next) = links.get(&at) {
                let NewerVersion::At(next) = next else {
                    // too far on to follow: the plain re-run, as before rows
                    // were followed at all
                    return;
                };
                if !kept.insert(next) {
                    break;
                }
                at = next;
            }
        }
        let rowids = table.rowids();
        candidates.retain(|c| rowids.get(pos(c)).is_some_and(|r| kept.contains(r)));
    }
}

impl crate::Engine {
    /// The statement is about to wait (`err` is `LockWouldBlock`) on its
    /// first run: remember the rows it matched, at `positions` of the
    /// table it names.
    pub(crate) fn note_epq_rows(
        &mut self,
        table: &str,
        qualified: bool,
        positions: impl IntoIterator<Item = usize>,
        err: &EngineError,
    ) {
        if !matches!(err, EngineError::LockWouldBlock) || self.epq.contains_key(&self.epq_owner()) {
            return;
        }
        if !matches!(
            self.current_isolation_level(),
            spg_sql::ast::IsolationLevel::ReadCommitted
                | spg_sql::ast::IsolationLevel::ReadUncommitted
        ) {
            return;
        }
        let Some(t) = self.active_catalog().get_written(table, qualified) else {
            return;
        };
        let rowids = t.rowids();
        let rows = positions
            .into_iter()
            .filter_map(|p| rowids.get(p).copied())
            .collect();
        let name = t.schema().name.clone();
        let owner = self.epq_owner();
        self.epq.insert(owner, EpqRows { table: name, rows });
        // the version an UPDATE replaced a matched row with is reclaimable
        // once that transaction commits, before this statement runs again;
        // measured with a VACUUM in between, the row was not updated at all
        let floor = self.vacuum_oldest_active();
        self.edit_epq_floors(|f| {
            f.insert(owner, floor);
        });
    }

    fn any_epq_floor(&self) -> bool {
        (self.shared.epq_floors_len).load(core::sync::atomic::Ordering::Acquire) != 0
    }

    /// The lowest vacuum floor a statement waiting to run again needs kept.
    pub(crate) fn epq_floor(&self) -> Option<u64> {
        if !self.any_epq_floor() {
            return None;
        }
        self.shared.epq_floors.lock().values().min().copied()
    }

    fn edit_epq_floors(&self, edit: impl FnOnce(&mut alloc::collections::BTreeMap<EpqOwner, u64>)) {
        let mut floors = self.shared.epq_floors.lock();
        edit(&mut floors);
        (self.shared.epq_floors_len).store(floors.len(), core::sync::atomic::Ordering::Release);
    }

    /// A run after a wait: keep only the candidates of `table` the first
    /// run matched, or their newer versions. `pos` gives each one's position.
    pub(crate) fn epq_retain<T>(
        &self,
        table: &Table,
        candidates: &mut alloc::vec::Vec<T>,
        pos: impl Fn(&T) -> usize,
    ) {
        if let Some(epq) = self.epq_rows() {
            epq.retain(table, candidates, pos);
        }
    }

    fn epq_owner(&self) -> EpqOwner {
        (self.session_id(), self.own_open_tx())
    }

    /// The rows the calling statement's first run matched, if this is a
    /// run after a wait.
    pub(crate) fn epq_rows(&self) -> Option<&EpqRows> {
        if self.epq.is_empty() {
            return None;
        }
        self.epq.get(&self.epq_owner())
    }

    /// [`Self::epq_rows`], taken out while the caller borrows a table;
    /// handed back with [`Self::put_epq_rows`].
    pub(crate) fn take_epq_rows(&mut self) -> Option<EpqRows> {
        if self.epq.is_empty() {
            return None;
        }
        let owner = self.epq_owner();
        self.epq.remove(&owner)
    }

    pub(crate) fn put_epq_rows(&mut self, rows: Option<EpqRows>) {
        if let Some(rows) = rows {
            let owner = self.epq_owner();
            self.epq.insert(owner, rows);
        }
    }

    /// The calling statement is done waiting: it ran, or failed for
    /// another reason.
    pub(crate) fn clear_epq(&mut self) {
        if !self.epq.is_empty() {
            let owner = self.epq_owner();
            self.epq.remove(&owner);
        }
        // also when a run after the wait failed with the rows taken out
        if self.any_epq_floor() {
            let owner = self.epq_owner();
            self.edit_epq_floors(|f| {
                f.remove(&owner);
            });
        }
    }

    /// The statement of the calling session gave up waiting; `tx` is the
    /// transaction block it ran in, if any.
    pub(crate) fn clear_epq_after_failed_wait(&mut self, tx: Option<crate::TxId>) {
        let session = self.session_id();
        self.epq.remove(&(session, tx));
        self.edit_epq_floors(|f| {
            f.remove(&(session, tx));
        });
    }

    /// The session is gone, and with it whatever its statements noted.
    pub(crate) fn clear_epq_of_session(&mut self, session: u32) {
        self.epq.retain(|(s, _), _| *s != session);
        self.edit_epq_floors(|f| f.retain(|(s, _), _| *s != session));
    }
}
