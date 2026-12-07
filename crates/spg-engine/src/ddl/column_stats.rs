//! A column's statistics, comment, publication entries and values stored
//! as the table's row type follow the column: renamed with it, dropped with it. PostgreSQL
//! files them by column number; they are filed by name here.

use super::row_type_values::Change;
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
        let held = self.held_row_type(tbl);
        self.alter_drop_column(tbl, column, if_exists, cascade)?;
        if let (Some((row_type, old)), Some((_, col))) = (&held, &noted) {
            self.follow_row_type_change(row_type, old, &Change::Drop(col))?;
        }
        if let Some(key) = key {
            self.change_table_statistics(&key, |s| s.drop_column(&key, &name));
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
        let held = self.held_row_type(tbl);
        let table = self
            .active_catalog()
            .get(tbl)
            .map(|t| (t.schema().name.clone(), t.schema().partition_role.is_none()));
        self.alter_rename_column(tbl, old, new)?;
        if let (Some((table, _)), Some((_, col))) = (&table, &noted) {
            let renamed = self.column_of(tbl, &to).map_or(to.clone(), |(_, c)| c);
            self.rename_published_column(table, col, &renamed)?;
        }
        if let (Some((row_type, def)), Some((_, col))) = (&held, &noted) {
            let renamed = self.column_of(tbl, &to).map_or(to.clone(), |(_, c)| c);
            self.follow_row_type_change(row_type, def, &Change::Rename(col, &renamed))?;
        }
        if let Some(key) = key {
            self.change_table_statistics(&key, |s| s.rename_column(&key, &from, &to));
        }
        if let Some((table, col)) = noted {
            let renamed = self.column_of(tbl, &to).map_or(to, |(_, c)| c);
            self.active_catalog_mut()
                .rename_column_comment(table, &col, &renamed);
        }
        if self.sess().speaks_mysql && table.is_some_and(|(_, ordinary)| ordinary) {
            self.mysql_note_alter_records(0);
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
