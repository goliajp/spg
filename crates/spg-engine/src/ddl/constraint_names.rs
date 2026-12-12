//! An undeclared constraint's name, written down.
//!
//! A constraint declared without a name is named after its table and
//! columns (`t_pkey`, `t_a_check`, `t_b_fkey`) when it is created, and it
//! keeps that name: PostgreSQL 18.6 still calls it `t_a_check` after `a` is
//! renamed and after `t` is. SPG derived the name each time it was read, so
//! a rename changed it, and a dump or `DROP CONSTRAINT` then named another
//! constraint than the one that had been created.

use alloc::collections::BTreeSet;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::{Engine, EngineError};
use spg_storage::StorageError;

impl Engine {
    /// Write each undeclared constraint's current name into it.
    pub(crate) fn freeze_constraint_names(&mut self, key: &str) {
        self.freeze_not_null_names(key, None);
        if let Some(tbl) = self.active_catalog().get_written(key, true) {
            let bare_old = spg_sql::namespace::bare_of(key).to_string();
            let uniq: Vec<String> = tbl
                .schema()
                .uniqueness_constraints
                .iter()
                .map(|uc| crate::system_catalog::pg_unique_conname(tbl, uc, &bare_old))
                .collect();
            let checks =
                crate::system_catalog::pg_check_connames(tbl, &bare_old, &tbl.schema().checks);
            // an unnamed key's name is suffixed 1, 2, … past every name the
            // relation's constraints already have, as PostgreSQL chooses it
            let fk_list = &tbl.schema().foreign_keys;
            let mut taken: BTreeSet<String> = (fk_list.iter().filter_map(|fk| fk.name.clone()))
                .chain(uniq.iter().cloned())
                .chain(checks.iter().cloned())
                .collect();
            let fks: Vec<String> = (fk_list.iter())
                .map(|fk| {
                    let base = crate::system_catalog::pg_fk_conname(tbl, fk, &bare_old);
                    if fk.name.is_some() {
                        return base;
                    }
                    let (mut name, mut i) = (base.clone(), 0);
                    while taken.contains(&name) {
                        i += 1;
                        name = alloc::format!("{base}{i}");
                    }
                    taken.insert(name.clone());
                    name
                })
                .collect();
            if let Some(tbl) = self.active_catalog_mut().get_written_mut(key, true) {
                let sch = tbl.schema_mut();
                for (uc, n) in sch.uniqueness_constraints.iter_mut().zip(uniq) {
                    uc.name.get_or_insert(n);
                }
                for (fk, n) in sch.foreign_keys.iter_mut().zip(fks) {
                    fk.name.get_or_insert(n);
                }
                for (ck, n) in sch.checks.iter_mut().zip(checks) {
                    ck.name.get_or_insert(n);
                }
            }
        }
    }
}

/// The column whose NOT NULL constraint is called `name`: its own name, or
/// the `<table>_<column>_not_null` it was made with.
pub(crate) fn not_null_column(table: &spg_storage::Table, tbl: &str, name: &str) -> Option<usize> {
    let rel = spg_sql::namespace::relname(tbl);
    table.schema().columns.iter().position(|c| {
        !c.nullable
            && c.not_null_name.as_deref().map_or_else(
                || alloc::format!("{rel}_{}_not_null", c.name) == name,
                |n| n == name,
            )
    })
}

impl Engine {
    /// v7.39 (read01 round 48) — `ALTER TABLE t RENAME CONSTRAINT old TO new`.
    /// Only constraints that carry a stored name can be renamed: an unnamed
    /// one has no name to change, and its synthesised `pg_constraint` name
    /// is derived, not stored. PG's wording here says "for table" (while
    /// DROP CONSTRAINT says "of relation") — matched verbatim.
    pub(super) fn alter_rename_constraint(
        &mut self,
        tbl: &str,
        old: &str,
        new: String,
    ) -> Result<(), EngineError> {
        let renamed = new.clone();
        self.rename_constraint_of(tbl, old, new)?;
        // the constraint keeps its oid, and what hangs off it
        let cat = self.active_catalog_mut();
        if let Some(key) = cat.get(tbl).map(|t| t.schema().name.clone()) {
            cat.move_table_child_oid(spg_storage::OidClass::Constraint, &key, old, &renamed);
        }
        Ok(())
    }

    fn rename_constraint_of(
        &mut self,
        tbl: &str,
        old: &str,
        new: String,
    ) -> Result<(), EngineError> {
        let table = self.active_catalog_mut().get_mut(tbl).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: tbl.into() })
        })?;
        if !constraint_name_taken(table, old) {
            return Err(EngineError::Unsupported(alloc::format!(
                "constraint \"{old}\" for table \"{}\" does not exist",
                spg_storage::shown_relname(tbl)
            )));
        }
        if constraint_name_taken(table, &new) {
            return Err(EngineError::Unsupported(alloc::format!(
                "constraint \"{new}\" for relation \"{rel}\" already exists",
                rel = spg_sql::namespace::relname(tbl)
            )));
        }
        let table_key = table.schema().name.clone();
        // a key by the name it shows, generated or given; its index shows the same
        let unique = (table.schema().uniqueness_constraints.iter())
            .position(|u| crate::system_catalog::pg_unique_conname(table, u, &table_key) == old);
        if let Some(at) = unique {
            table.schema_mut().uniqueness_constraints[at].name = Some(new.clone());
            self.active_catalog_mut().move_table_child_oid(
                spg_storage::OidClass::ConstraintIndex,
                &table_key,
                old,
                &new,
            );
            let cat = self.active_catalog_mut();
            crate::system_catalog::unique_triggers::move_key(cat, &table_key, old, &new);
            return Ok(());
        }
        let sch = table.schema_mut();
        if let Some(f) = sch
            .foreign_keys
            .iter_mut()
            .find(|f| f.name.as_deref() == Some(old))
        {
            f.name = Some(new.clone());
            let cat = self.active_catalog_mut();
            crate::system_catalog::ri_triggers::move_key(cat, &table_key, old, &new);
            return Ok(());
        }
        for c in &mut sch.checks {
            if c.name.as_deref() == Some(old) {
                c.name = Some(new);
                return Ok(());
            }
        }
        for c in &mut sch.columns {
            if !c.nullable && c.not_null_name.as_deref() == Some(old) {
                c.not_null_name = Some(new);
                return Ok(());
            }
        }
        Ok(())
    }
}

/// v7.39 (read01 round 48) — is `name` already taken by a constraint on this
/// table? Checks the stored names of foreign keys, uniqueness constraints and
/// CHECKs. Constraints written before FILE_VERSION 60 have no stored name, so
/// they can't collide here — they are still reachable by their synthesised
/// name through `resolve_constraint`.
pub(super) fn constraint_name_taken(table: &spg_storage::Table, name: &str) -> bool {
    let sch = table.schema();
    sch.foreign_keys
        .iter()
        .any(|f| f.name.as_deref() == Some(name))
        || (sch.uniqueness_constraints.iter())
            .any(|u| crate::system_catalog::pg_unique_conname(table, u, &sch.name) == name)
        || sch.checks.iter().any(|c| c.name.as_deref() == Some(name))
        || sch
            .columns
            .iter()
            .any(|c| !c.nullable && c.not_null_name.as_deref() == Some(name))
}

impl Engine {
    /// `DROP CONSTRAINT IF EXISTS` of a name the table does not have.
    pub(super) fn skip_missing_constraint(
        &mut self,
        tbl: &str,
        name: &str,
    ) -> Result<(), crate::EngineError> {
        self.notice(alloc::format!(
            "constraint \"{name}\" of relation \"{}\" does not exist, skipping",
            spg_sql::namespace::relname(tbl)
        ));
        Ok(())
    }

    /// The table in this database whose primary key or unique constraint is
    /// backed by the index named `index`.
    pub(super) fn table_keyed_by(&self, index: &str) -> Option<String> {
        let cat = self.active_catalog();
        cat.iter_tables()
            .filter(|t| cat.in_current_database(&t.schema().name))
            .find(|t| {
                let key = &t.schema().name;
                (t.schema().uniqueness_constraints.iter())
                    .any(|u| crate::system_catalog::pg_unique_conname(t, u, key) == index)
            })
            .map(|t| t.schema().name.clone())
    }
}
