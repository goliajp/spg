//! Every relation key a schema or a database owns, and dropping one by its key.

use alloc::string::String;
use alloc::vec::Vec;

use crate::Engine;

impl Engine {
    pub(crate) fn relations_in_schema(&self, schema: &str) -> Vec<String> {
        let cat = self.active_catalog();
        let mine = |key: &String| cat.in_schema_here(key, schema);
        let mut out: Vec<String> = cat.table_names().into_iter().filter(mine).collect();
        out.extend(cat.sequences_all().keys().filter(|k| mine(k)).cloned());
        out.extend(cat.views_all().keys().filter(|k| mine(k)).cloned());
        out
    }

    /// 9.0.0 (C8) — every relation key this database owns.
    pub(crate) fn relations_in_database(&self, database: &str) -> Vec<String> {
        let cat = self.active_catalog();
        let mine = |key: &String| spg_sql::namespace::database_of(key) == Some(database);
        let mut out: Vec<String> = cat.table_names().into_iter().filter(mine).collect();
        out.extend(cat.sequences_all().keys().filter(|k| mine(k)).cloned());
        out.extend(cat.views_all().keys().filter(|k| mine(k)).cloned());
        out
    }

    /// 9.0.0 (C9) — drop one relation by its key, whichever kind it is.
    /// A materialized view goes with its registration and the change
    /// tracking kept for it, as a named `DROP MATERIALIZED VIEW` takes it.
    pub(crate) fn drop_relation_key(&mut self, key: &str) {
        if self.active_catalog().materialized_views().contains_key(key) {
            self.active_catalog_mut().drop_materialized_view_source(key);
            self.retire_matview_maintenance(key);
        }
        let cat = self.active_catalog_mut();
        cat.drop_table(key);
        cat.drop_sequence(key);
        cat.drop_view(key);
    }
}
