//! An undeclared constraint's name, written down.
//!
//! A constraint declared without a name is named after its table and
//! columns (`t_pkey`, `t_a_check`, `t_b_fkey`) when it is created, and it
//! keeps that name: PostgreSQL 18.6 still calls it `t_a_check` after `a` is
//! renamed and after `t` is. SPG derived the name each time it was read, so
//! a rename changed it, and a dump or `DROP CONSTRAINT` then named another
//! constraint than the one that had been created.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::Engine;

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
            let fks: Vec<String> = tbl
                .schema()
                .foreign_keys
                .iter()
                .map(|fk| crate::system_catalog::pg_fk_conname(tbl, fk, &bare_old))
                .collect();
            let checks =
                crate::system_catalog::pg_check_connames(tbl, &bare_old, &tbl.schema().checks);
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
