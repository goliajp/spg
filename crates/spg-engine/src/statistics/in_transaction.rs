//! The statistics a transaction gathers are its own until it commits, as
//! PostgreSQL's `pg_statistic` rows are: they go with a ROLLBACK, or a
//! ROLLBACK TO an earlier savepoint.

use alloc::borrow::Cow;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ColumnStats, Statistics};
use crate::Engine;
use crate::shared_value::Shared;

/// Per table (by statistics key), all its columns' statistics.
pub(crate) type ByTable = BTreeMap<String, BTreeMap<String, ColumnStats>>;

#[derive(Debug, Clone, Default)]
pub(crate) struct TxStatistics {
    tables: Shared<ByTable>,
    /// the open savepoints, innermost last, with what stood at each
    savepoints: Vec<(String, Shared<ByTable>)>,
}

impl TxStatistics {
    pub(crate) fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }

    /// What [`Self::go_back`] goes back to.
    pub(crate) fn mark(&self) -> Shared<ByTable> {
        self.tables.clone()
    }

    /// Back to `mark`, which no savepoint was made or ended since.
    pub(crate) fn go_back(&mut self, mark: Shared<ByTable>) {
        self.tables = mark;
    }

    pub(crate) fn savepoint(&mut self, name: &str) {
        self.savepoints
            .push((String::from(name), self.tables.clone()));
    }

    pub(crate) fn rollback_to(&mut self, name: &str) {
        if let Some(at) = self.savepoints.iter().rposition(|(n, _)| n == name) {
            self.tables = self.savepoints[at].1.clone();
            self.savepoints.truncate(at + 1);
        }
    }

    pub(crate) fn release(&mut self, name: &str) {
        if let Some(at) = self.savepoints.iter().rposition(|(n, _)| n == name) {
            self.savepoints.truncate(at);
        }
    }

    /// File what the transaction gathered among `all`.
    pub(crate) fn apply_to(&self, all: &mut Statistics) {
        for (table, columns) in self.tables.iter() {
            all.clear_table(table);
            for (column, stats) in columns {
                all.set(table.clone(), column.clone(), stats.clone());
            }
        }
        all.bump_version();
    }
}

impl Engine {
    /// The statistics the current statement sees.
    pub(crate) fn seen_statistics(&self) -> Cow<'_, Statistics> {
        let all = &self.world.statistics;
        match self.current_tx.and_then(|tx| self.tx_catalogs.get(&tx)) {
            Some(st) if !st.statistics.is_empty() => {
                let mut own = all.clone();
                st.statistics.apply_to(&mut own);
                Cow::Owned(own)
            }
            _ => Cow::Borrowed(all),
        }
    }

    /// Change the statistics filed under `table`: the transaction's own in
    /// a transaction block, everyone's outside one.
    pub(crate) fn change_table_statistics(
        &mut self,
        table: &str,
        change: impl FnOnce(&mut Statistics),
    ) {
        let open = self
            .current_tx
            .filter(|tx| self.tx_catalogs.contains_key(tx));
        let Some(tx) = open else {
            change(&mut self.world.statistics);
            return;
        };
        let mut seen = self.seen_statistics().into_owned();
        change(&mut seen);
        let columns = (seen.iter().filter(|((t, _), _)| t == table))
            .map(|((_, c), s)| (c.clone(), s.clone()))
            .collect();
        if let Some(st) = self.tx_catalogs.get_mut(&tx) {
            st.statistics.tables.insert(String::from(table), columns);
        }
    }
}
