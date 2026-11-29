//! The key a relation a statement creates is stored under.

use alloc::string::String;

use crate::Engine;

impl Engine {
    /// 9.0.0 (C8) — a key that names its schema, inside the database this session is on.
    pub(crate) fn qualified_creation_key(&self, key: &str) -> String {
        // a MySQL `db.t` names its database
        if spg_sql::namespace::database_of(key).is_some_and(|d| !d.is_empty()) {
            return self.active_catalog().in_this_database(key).into_owned();
        }
        match self.active_catalog().effective_database() {
            None => String::from(key),
            Some(db) => {
                let (schema, name) = spg_sql::namespace::split_key(key);
                spg_sql::namespace::database_key(&db, schema, name)
            }
        }
    }
}
