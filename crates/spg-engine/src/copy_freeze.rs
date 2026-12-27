//! What `COPY … FREEZE` requires, as PostgreSQL 18.6 enforces it. The rows
//! go in already frozen, visible to every snapshot, which is safe only
//! while no other transaction can see the table: so it must have been
//! created, truncated or rewritten in the current subtransaction, no cursor
//! may be open, and a partitioned table is refused outright.

use alloc::borrow::Cow;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::shared_value::Shared;
use crate::statistics::in_transaction::TxStatistics;
use crate::{Engine, EngineError};

/// Per table: the subtransaction that created it, and the one that last gave
/// it new storage.
type Marks = Shared<BTreeMap<u32, (Option<u32>, Option<u32>)>>;

/// Which subtransaction made each table new, by OID. Subtransactions are
/// numbered as they start; 0 is the transaction itself.
#[derive(Debug, Clone, Default)]
pub(crate) struct FreshTables {
    /// the open savepoints, innermost last, each with its subtransaction
    open: Vec<(String, u32)>,
    started: u32,
    marks: Marks,
    /// no table is marked by a later subtransaction than this one
    newest: u32,
}

/// Where [`FreshTables::go_back`] goes back to.
#[derive(Debug)]
pub(crate) struct FreshMark {
    /// how many savepoints were open
    open: usize,
    started: u32,
    marks: Marks,
    newest: u32,
}

impl FreshTables {
    fn current(&self) -> u32 {
        self.open.last().map_or(0, |(_, s)| *s)
    }

    pub(crate) fn savepoint(&mut self, name: &str) {
        self.started += 1;
        self.open.push((String::from(name), self.started));
    }

    /// `RELEASE`: the subtransactions from `name` inward end, and the
    /// tables they made new are new in the one around them.
    pub(crate) fn release(&mut self, name: &str) {
        if let Some(first) = self.end_from(name) {
            let parent = Some(self.current());
            self.remap(first, parent);
        }
    }

    /// `ROLLBACK TO`: those subtransactions abort, and what they made new
    /// is not new any more, even a table truncated before them; a fresh
    /// subtransaction starts under the same name.
    pub(crate) fn rollback_to(&mut self, name: &str) {
        if let Some(first) = self.end_from(name) {
            self.remap(first, None);
            self.savepoint(name);
        }
    }

    pub(crate) fn mark(&self) -> FreshMark {
        FreshMark {
            open: self.open.len(),
            started: self.started,
            marks: self.marks.clone(),
            newest: self.newest,
        }
    }

    /// Back to `mark`, whose open savepoints are all open still: the
    /// subtransactions begun since abort, as after [`Self::rollback_to`];
    /// without one, a statement is taken back to run again.
    pub(crate) fn go_back(&mut self, mark: FreshMark) {
        let since = self.open.get(mark.open).map(|(_, s)| *s);
        self.open.truncate(mark.open);
        if let Some(first) = since {
            self.remap(first, None);
        } else {
            (self.started, self.newest) = (mark.started, mark.newest);
            self.marks = mark.marks;
        }
    }

    /// The subtransactions from `name` inward end: the first of them.
    fn end_from(&mut self, name: &str) -> Option<u32> {
        let at = self.open.iter().rposition(|(n, _)| n == name)?;
        let first = self.open[at].1;
        self.open.truncate(at);
        Some(first)
    }

    /// The subtransactions from `first` on have ended.
    fn remap(&mut self, first: u32, to: Option<u32>) {
        if self.newest < first {
            return;
        }
        for (created, renewed) in self.marks.values_mut() {
            for mark in [created, renewed] {
                if mark.is_some_and(|s| s >= first) {
                    *mark = to;
                }
            }
        }
    }
}

fn refused(sqlstate: &'static str, message: &str) -> EngineError {
    EngineError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message: String::from(message),
    }
}

impl Engine {
    /// Apply a savepoint command to this transaction's records.
    pub(crate) fn with_tx_marks(&mut self, f: impl FnOnce(&mut FreshTables, &mut TxStatistics)) {
        if let Some(st) = self.current_tx.and_then(|tx| self.tx_catalogs.get_mut(&tx)) {
            f(&mut st.fresh_tables, &mut st.statistics);
        }
    }

    /// The table stored under `key` is new in the current subtransaction:
    /// `created` by it, or else given new storage (TRUNCATE, a rewrite).
    pub(crate) fn note_fresh_table(&mut self, key: &str, created: bool) {
        let cat = self.active_catalog();
        let oid = cat.get(key).map(|t| t.schema().name.as_str());
        let Some(oid) = oid.and_then(|k| cat.oid_of(spg_storage::OidClass::Table, k)) else {
            return;
        };
        self.with_tx_marks(|f, _| {
            let now = Some(f.current());
            f.newest = f.newest.max(f.current());
            let (c, r) = f.marks.entry(oid).or_default();
            *(if created { c } else { r }) = now;
        });
    }

    /// Refuse a `COPY … FREEZE` into `table` that PostgreSQL refuses, in
    /// the transaction slot `tx`; a refusal inside a transaction block
    /// aborts it, as any failed statement does.
    ///
    /// # Errors
    /// 0A000 for a partitioned table, 25000 while a cursor is open, 55000
    /// when the table is not new in the current subtransaction.
    pub fn check_copy_freeze(
        &mut self,
        tx: crate::TxId,
        table: &str,
        qualified: bool,
    ) -> Result<(), EngineError> {
        let saved = self.current_tx.replace(tx);
        let refused = self.copy_freeze_refusal(table, qualified);
        if refused.is_err() && self.is_tx_open(tx) {
            self.set_current_tx_aborted(true);
        }
        self.current_tx = saved;
        refused
    }

    fn copy_freeze_refusal(&self, table: &str, qualified: bool) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let Some(t) = cat.get_written(table, qualified) else {
            return Ok(());
        };
        if t.schema().partitioned_as().is_some() {
            return Err(refused(
                "0A000",
                "cannot perform COPY FREEZE on a partitioned table",
            ));
        }
        if !self.sess().cursors.is_empty() {
            return Err(refused(
                "25000",
                "cannot perform COPY FREEZE because of prior transaction activity",
            ));
        }
        let fresh = self
            .current_tx
            .and_then(|tx| self.tx_catalogs.get(&tx))
            .and_then(|st| {
                let f = &st.fresh_tables;
                let oid = cat.oid_of(spg_storage::OidClass::Table, &t.schema().name)?;
                let (c, r) = f.marks.get(&oid)?;
                let now = Some(f.current());
                Some(*c == now || *r == now)
            });
        if fresh != Some(true) {
            return Err(refused(
                "55000",
                "cannot perform COPY FREEZE because the table was not created or truncated in the current subtransaction",
            ));
        }
        Ok(())
    }
}
