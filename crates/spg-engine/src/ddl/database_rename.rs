//! `ALTER DATABASE d RENAME TO d2`, as on PostgreSQL: not the database the
//! session is on, nor one another session is on; by its owner holding
//! CREATEDB. The database's relations carry its name in their keys and
//! move with it; a view's body names relations without their database.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::SEP;

use crate::{Engine, EngineError};

fn refused(msg: String) -> EngineError {
    EngineError::Unsupported(msg)
}

/// `key` in database `to` instead of the one its first part names.
fn in_database(key: &str, to: &str) -> String {
    match key.split_once(SEP) {
        Some((_, rest)) => format!("{to}{SEP}{rest}"),
        None => String::from(key),
    }
}

impl Engine {
    pub(crate) fn rename_database(&mut self, name: &str, to: &str) -> Result<(), EngineError> {
        let current = self.session_param("spg.database").unwrap_or("spg");
        if current == name {
            return Err(refused(String::from("current database cannot be renamed")));
        }
        if !self.active_catalog().created_databases().contains(name) {
            return Err(refused(format!("database \"{name}\" does not exist")));
        }
        self.check_drop_database(name)?;
        if !(self.is_superuser() || self.role_flags(self.current_role()).createdb) {
            return Err(refused(String::from(
                "permission denied to rename database",
            )));
        }
        if self.listed_database_names().contains(to) {
            return Err(refused(format!("database \"{to}\" already exists")));
        }
        let others = self.activity_provider.map_or(0, |rows| {
            let me = crate::host::backend_pid();
            rows()
                .iter()
                .filter(|r| r.database == name && r.pid != me)
                .count()
        });
        if others > 0 {
            let sessions = if others == 1 {
                String::from("There is 1 other session using the database.")
            } else {
                format!("There are {others} other sessions using the database.")
            };
            return Err(refused(format!(
                "database \"{name}\" is being accessed by other users\nDETAIL:  {sessions}"
            )));
        }
        let relations: Vec<(String, String)> = self
            .relations_in_database(name)
            .into_iter()
            .map(|k| {
                let moved = in_database(&k, to);
                (k, moved)
            })
            .collect();
        self.active_catalog_mut().rename_created_database(name, to);
        for (old, new) in &relations {
            let cat = self.active_catalog_mut();
            if cat.sequences_all().contains_key(old) {
                cat.rename_sequence(old, new)
            } else if cat.views_all().contains_key(old) {
                cat.rename_view(old, new)
            } else if cat.materialized_views().contains_key(old) {
                cat.rename_materialized_view(old, new)
            } else {
                cat.rename_table(old, new)
            }
            .map_err(EngineError::Storage)?;
            self.shared.move_table_stats(old, new);
        }
        Ok(())
    }
}
