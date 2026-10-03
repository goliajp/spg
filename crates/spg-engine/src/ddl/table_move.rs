//! What follows a table into another schema (`ALTER TABLE … SET SCHEMA`),
//! as on PostgreSQL: the sequences it owns, the defaults that name them,
//! its write counters, and the views that name it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::{bare_of, display_key, qualified_key};

use crate::{Engine, EngineError};

impl Engine {
    /// After the table keyed `old` became `new`, in `schema`.
    pub(super) fn follow_table_move(
        &mut self,
        old: &str,
        new: &str,
        schema: &str,
    ) -> Result<(), EngineError> {
        let owned: Vec<(String, String)> = self
            .active_catalog()
            .sequences_all()
            .iter()
            .filter(|(_, d)| d.owned_by.as_ref().is_some_and(|(t, _)| t == new))
            .map(|(k, _)| (k.clone(), qualified_key(schema, bare_of(k))))
            .filter(|(from, to)| from != to)
            .collect();
        for (from, to) in &owned {
            self.active_catalog_mut()
                .rename_sequence(from, to)
                .map_err(EngineError::Storage)?;
        }
        if let Some(t) = self.active_catalog_mut().get_mut(new) {
            for c in &mut t.schema_mut().columns {
                let target = c
                    .default_text
                    .as_deref()
                    .and_then(crate::system_catalog::nextval_target);
                if let Some((_, to)) = owned.iter().find(|(from, _)| Some(from) == target.as_ref())
                {
                    c.default_text =
                        Some(alloc::format!("nextval('{}'::regclass)", display_key(to)));
                }
            }
        }
        let mut writes = self.shared.table_write_stats.lock();
        if let Some(stats) = writes.remove(old) {
            writes.insert(String::from(new), stats);
        }
        drop(writes);
        self.rewrite_view_bodies_for_rename(old, new);
        Ok(())
    }
}
