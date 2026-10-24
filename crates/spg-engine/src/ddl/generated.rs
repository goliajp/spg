//! Stored generated columns computed again over a table's rows: after
//! `ALTER COLUMN … SET EXPRESSION`, and for a column `ADD COLUMN` adds.

use alloc::vec::Vec;

use spg_storage::{ColumnSchema, StorageError};

use crate::{Engine, EngineError};

impl Engine {
    /// Every row of the table under `key` again, its generated columns
    /// computed as `cols` declares them; a row deleted out of every
    /// snapshot's sight is not, as PostgreSQL's rewrite leaves it behind.
    pub(crate) fn regenerate_rows(
        &mut self,
        key: &str,
        cols: &[ColumnSchema],
    ) -> Result<(), EngineError> {
        let horizon = self.version_prune_horizon();
        let table = self
            .active_catalog_mut()
            .get_by_key_mut(key)
            .ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound { name: key.into() })
            })?;
        table.set_prune_horizon(horizon);
        let (mut positions, mut rows) = (Vec::new(), Vec::new());
        for (i, r) in table.rows().iter().enumerate() {
            if !table.dead_to_all(i) {
                positions.push(i);
                rows.push(r.values.clone());
            }
        }
        let mysql = self.sess().speaks_mysql;
        crate::dml::apply_generated_stored_columns(self, cols, &mut rows, mysql)?;
        let table = self
            .active_catalog_mut()
            .get_by_key_mut(key)
            .expect("found above");
        for (i, values) in positions.into_iter().zip(rows) {
            table.update_row(i, values)?;
        }
        Ok(())
    }

    /// [`Self::regenerate_rows`] by the table's own columns.
    pub(crate) fn regenerate_table(&mut self, key: &str) -> Result<(), EngineError> {
        let cols = (self.active_catalog().get_by_key(key)).map(|t| t.schema().columns.clone());
        self.regenerate_rows(key, &cols.unwrap_or_default())
    }
}
