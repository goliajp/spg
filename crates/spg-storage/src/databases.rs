//! A database `CREATE DATABASE` made, renamed: what names it by its name.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Catalog, NonTableKind, OidClass};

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
        self.move_oid(OidClass::Database, old, new);
        let comment = crate::CommentTarget::Database {
            name: String::from(old),
        };
        if let Some(text) = self.comments.make_mut().remove(&comment) {
            let to = crate::CommentTarget::Database {
                name: String::from(new),
            };
            self.comments.make_mut().insert(to, text);
        }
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

    /// A number for each database `CREATE DATABASE` made that has none: one
    /// made now, or by an image from before databases were numbered.
    pub(crate) fn number_databases(&mut self) {
        let missing: Vec<String> = (self.created_databases.iter())
            .filter(|n| self.oid_of(OidClass::Database, n).is_none())
            .cloned()
            .collect();
        for name in missing {
            self.assign_oid(OidClass::Database, &name);
        }
    }
}
