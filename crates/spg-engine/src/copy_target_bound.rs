//! 9.2.0 — the relation a COPY names, bound once when the COPY starts.
//!
//! Each record of a COPY FROM runs an INSERT that named the table again,
//! so a BEFORE row trigger that moved the search path
//! (`set_config('search_path', 'nowhere', true)`) left the next record
//! with `relation "d" does not exist`. PostgreSQL 18.6 binds the name
//! once and fills that relation to the last record.

use alloc::string::String;

use spg_sql::namespace::is_qualified;
use spg_storage::Catalog;

use crate::Engine;

impl Engine {
    /// `table` as the key the search path takes it to now, written with
    /// its schema. A written schema, a MySQL name, a temporary table (its
    /// key is bare and is not the name) and a name the path does not reach
    /// are kept.
    pub(crate) fn bound_copy_target(
        &self,
        cat: &Catalog,
        table: &str,
        qualified: bool,
    ) -> (String, bool) {
        if self.sess().speaks_mysql || qualified || is_qualified(table) {
            return (String::from(table), qualified);
        }
        match cat.path_key(table) {
            Some(key) if is_qualified(&key) || key == table => (key, true),
            _ => (String::from(table), qualified),
        }
    }
}
