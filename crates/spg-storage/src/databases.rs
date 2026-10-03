//! A database `CREATE DATABASE` made, renamed: what names it by its name.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Catalog, NonTableKind};

impl Catalog {
    /// `old` under the name `new`, with its owner and its per-role
    /// settings; its relations are the caller's to move. `false`
    /// when no `CREATE DATABASE` made `old`.
    pub fn rename_created_database(&mut self, old: &str, new: &str) -> bool {
        if !self.created_databases.make_mut().remove(old) {
            return false;
        }
        self.created_databases.make_mut().insert(String::from(new));
        self.move_object_owner(NonTableKind::Database, old, new);
        let keys: Vec<(String, String)> = self
            .db_role_settings
            .keys()
            .filter(|(db, _)| db == old)
            .cloned()
            .collect();
        for key in keys {
            let settings = self
                .db_role_settings
                .make_mut()
                .remove(&key)
                .expect("listed");
            self.db_role_settings
                .make_mut()
                .insert((String::from(new), key.1), settings);
        }
        true
    }
}
