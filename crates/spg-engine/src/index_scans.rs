//! The scans DDL makes of a table, as PostgreSQL 18.6 counts them in
//! `pg_stat_user_tables`: building an index reads the table once. SPG did
//! not count it.

use crate::Engine;

impl Engine {
    /// The table keyed `key`'s index count, which a statement is measured against.
    pub(crate) fn index_count(&self, key: &str) -> Option<usize> {
        Some(self.active_catalog().get(key)?.indices().len())
    }

    /// Count a scan for each index the statement built on `key`; `before` is `None` for a table
    /// the statement created.
    pub(crate) fn note_index_builds(&self, key: &str, before: Option<usize>) {
        let Some(t) = self.active_catalog().get(key) else {
            return;
        };
        for _ in before.unwrap_or(0)..t.indices().len() {
            t.note_seq_scan();
        }
    }
}
