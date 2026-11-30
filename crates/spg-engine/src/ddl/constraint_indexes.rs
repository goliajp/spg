//! A dropped PRIMARY KEY or UNIQUE constraint takes its index with it, as
//! PostgreSQL drops the index a constraint owns; SPG left `t_pkey` (and a
//! composite key's probe index) behind, and MySQL's SHOW CREATE TABLE then
//! listed it as a KEY.

use alloc::string::String;
use alloc::vec::Vec;

use crate::Engine;

impl Engine {
    /// MySQL's `DROP INDEX name` of a key a constraint keeps: `PRIMARY`, the
    /// primary key, or a UNIQUE key by the name SHOW CREATE TABLE gives it.
    /// Whether one was dropped.
    pub(super) fn drop_mysql_key(
        &mut self,
        table: &str,
        name: &str,
    ) -> Result<bool, crate::EngineError> {
        let Some(t) = self.active_catalog().get(table) else {
            return Ok(false);
        };
        let rel = spg_sql::namespace::relname(table);
        let shown = |uc: &spg_storage::UniquenessConstraint| {
            let n = (uc.name.clone())
                .unwrap_or_else(|| crate::system_catalog::pg_unique_conname(t, uc, rel));
            if uc.is_primary_key {
                String::from("PRIMARY")
            } else {
                n
            }
        };
        let ucs = &t.schema().uniqueness_constraints;
        let Some(at) = ucs
            .iter()
            .position(|uc| shown(uc).eq_ignore_ascii_case(name))
        else {
            return Ok(false);
        };
        if ucs[at].is_primary_key {
            self.alter_drop_primary_key(table)?;
        } else {
            self.drop_unique_at(table, at)?;
        }
        Ok(true)
    }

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

    /// Drops the indexes that backed a removed constraint over `columns`, but
    /// one, when a constraint over the same columns is left: a key added over
    /// columns an index already covers shares it (a PRIMARY KEY added over a
    /// UNIQUE column builds none), and dropping it would leave that one none.
    pub(super) fn drop_constraint_indexes(&mut self, table: &str, columns: &[usize]) {
        let Some(t) = self.active_catalog().get(table) else {
            return;
        };
        let owned = |i: &&spg_storage::Index| {
            let positions =
                core::iter::once(i.column_position).chain(i.extra_column_positions.iter().copied());
            (i.constraint_backing || i.constraint_internal) && positions.eq(columns.iter().copied())
        };
        let mut names: Vec<String> = (t.indices().iter().filter(owned))
            .map(|i| i.name.clone())
            .collect();
        if (t.schema().uniqueness_constraints.iter()).any(|u| u.columns == columns) {
            names.pop();
        }
        for name in names {
            self.active_catalog_mut().drop_named_index_on(table, &name);
        }
    }
}
