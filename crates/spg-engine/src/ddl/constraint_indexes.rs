//! A dropped PRIMARY KEY or UNIQUE constraint takes its index with it, as
//! PostgreSQL drops the index a constraint owns; SPG left `t_pkey` (and a
//! composite key's probe index) behind, and MySQL's SHOW CREATE TABLE then
//! listed it as a KEY.

use alloc::string::String;
use alloc::vec::Vec;

use crate::Engine;

impl Engine {
    /// Drops `table`'s `at`th PRIMARY KEY / UNIQUE constraint and its index.
    pub(super) fn drop_unique_at(
        &mut self,
        table: &str,
        at: usize,
    ) -> Result<(), crate::EngineError> {
        let t = self.active_catalog_mut().get_mut(table).ok_or_else(|| {
            crate::EngineError::Storage(spg_storage::StorageError::TableNotFound {
                name: table.into(),
            })
        })?;
        let columns = t.schema_mut().uniqueness_constraints.remove(at).columns;
        self.drop_constraint_indexes(table, &columns);
        Ok(())
    }

    /// Drops the indexes that backed a removed constraint over `columns`.
    pub(super) fn drop_constraint_indexes(&mut self, table: &str, columns: &[usize]) {
        let Some(t) = self.active_catalog().get(table) else {
            return;
        };
        let owned = |i: &&spg_storage::Index| {
            let positions =
                core::iter::once(i.column_position).chain(i.extra_column_positions.iter().copied());
            (i.constraint_backing || i.constraint_internal) && positions.eq(columns.iter().copied())
        };
        let names: Vec<String> = t
            .indices()
            .iter()
            .filter(owned)
            .map(|i| i.name.clone())
            .collect();
        for name in names {
            self.active_catalog_mut().drop_named_index_on(table, &name);
        }
    }
}
