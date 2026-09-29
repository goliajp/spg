//! A column's statistics and comment follow the column: renamed with it,
//! dropped with it. PostgreSQL files them by column number; they are
//! filed by name here, and a rename left the column with none.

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
        let noted = self.column_of(tbl, &column);
        let name = column.clone();
        self.alter_drop_column(tbl, column, if_exists, cascade)?;
        if let Some(key) = key {
            self.world.statistics.drop_column(&key, &name);
        }
        if let Some((table, col)) = noted {
            self.active_catalog_mut().drop_column_comment(table, &col);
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
        let noted = self.column_of(tbl, &old);
        let (from, to) = (old.clone(), new.clone());
        self.alter_rename_column(tbl, old, new)?;
        if let Some(key) = key {
            self.world.statistics.rename_column(&key, &from, &to);
        }
        if let Some((table, col)) = noted {
            let renamed = self.column_of(tbl, &to).map_or(to, |(_, c)| c);
            self.active_catalog_mut()
                .rename_column_comment(table, &col, &renamed);
        }
        Ok(())
    }

    /// Table `tbl`'s OID and the column `name` names, as stored.
    fn column_of(&self, tbl: &str, name: &str) -> Option<(u32, String)> {
        let cat = self.active_catalog();
        let column = cat
            .get(tbl)?
            .schema()
            .columns
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))?
            .name
            .clone();
        let oid = crate::eval::regclass_name_to_oid(cat, tbl)?;
        Some((u32::try_from(oid).ok()?, column))
    }
}
