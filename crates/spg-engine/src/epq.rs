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
//! candidate. Here the first run notes the keys (the table's replica
//! identity) of the rows it matched, and a run after the wait keeps only
//! rows with those keys — at their newest version, tested by the same
//! WHERE. A table without such a key keeps the plain re-run.
//!
//! What a statement noted belongs to its session, and within it to the
//! transaction block it runs in: the engine is shared, and another
//! statement runs between the wait and the run after it. Not to the
//! transaction id alone — a host gives an autocommit statement a fresh
//! one on every try.

extern crate alloc;

use alloc::string::String;

use spg_storage::Table;

use crate::EngineError;

/// Whose statement noted the rows: its session, and the transaction block
/// it runs in (`None` outside one).
pub(crate) type EpqOwner = (u32, Option<crate::TxId>);

/// The keys the first run of this statement matched, on one table.
#[derive(Debug)]
pub(crate) struct EpqRows {
    table: String,
    keys: hashbrown::HashSet<String>,
}

impl EpqRows {
    /// Keep the candidates of `table` whose key the first run matched.
    pub(crate) fn retain<T>(
        &self,
        table: &Table,
        candidates: &mut alloc::vec::Vec<T>,
        pos: impl Fn(&T) -> usize,
    ) {
        if self.table != table.schema().name {
            return;
        }
        let Some(key_cols) = crate::row_redo::replica_identity(table) else {
            return;
        };
        candidates
            .retain(|c| row_key(table, &key_cols, pos(c)).is_some_and(|k| self.keys.contains(&k)));
    }
}

/// The key the row at `pos` carries in `table`, as the aggregate encoder
/// spells a tuple; `None` for a table without a replica identity.
fn row_key(table: &Table, key_cols: &[usize], pos: usize) -> Option<String> {
    let values = table.row_values_at(pos)?;
    let key: alloc::vec::Vec<spg_storage::Value<'static>> = key_cols
        .iter()
        .map(|&c| values.get(c).cloned().unwrap_or(spg_storage::Value::Null))
        .collect();
    Some(crate::aggregate::encode_key(&key))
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
        let Some(key_cols) = crate::row_redo::replica_identity(t) else {
            return;
        };
        let keys = positions
            .into_iter()
            .filter_map(|p| row_key(t, &key_cols, p))
            .collect();
        let name = t.schema().name.clone();
        let owner = self.epq_owner();
        self.epq.insert(owner, EpqRows { table: name, keys });
    }

    /// A run after a wait: keep only the candidates of `table` whose key
    /// the first run matched. `pos` gives each candidate's position.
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
    }

    /// The statement of the calling session gave up waiting; `tx` is the
    /// transaction block it ran in, if any.
    pub(crate) fn clear_epq_after_failed_wait(&mut self, tx: Option<crate::TxId>) {
        let session = self.session_id();
        self.epq.remove(&(session, tx));
    }

    /// The session is gone, and with it whatever its statements noted.
    pub(crate) fn clear_epq_of_session(&mut self, session: u32) {
        self.epq.retain(|(s, _), _| *s != session);
    }
}
