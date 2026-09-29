//! A column's statistics follow the column: renamed with it, dropped
//! with it. PostgreSQL files them by column number; they are filed by
//! name here, and a rename left the column with none.

use super::*;

impl Engine {
    pub(super) fn drop_column_and_its_stats(
        &mut self,
        tbl: &str,
        column: String,
        if_exists: bool,
        cascade: bool,
    ) -> Result<(), EngineError> {
        let key = self.stats_key_named(tbl);
        let name = column.clone();
        self.alter_drop_column(tbl, column, if_exists, cascade)?;
        if let Some(key) = key {
            self.world.statistics.drop_column(&key, &name);
        }
        Ok(())
    }

    pub(super) fn rename_column_and_its_stats(
        &mut self,
        tbl: &str,
        old: String,
        new: String,
    ) -> Result<(), EngineError> {
        let key = self.stats_key_named(tbl);
        let (from, to) = (old.clone(), new.clone());
        self.alter_rename_column(tbl, old, new)?;
        if let Some(key) = key {
            self.world.statistics.rename_column(&key, &from, &to);
        }
        Ok(())
    }
}
