//! A database `CREATE DATABASE` made, renamed: what names it by its name.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::{database_key, database_of, split_key};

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
        self.move_database_schemas(old, new);
        self.move_database_routines(old, new);
        self.move_oid(OidClass::Database, old, new);
        self.move_database_attachments(old, new);
        true
    }

    /// What is recorded under a database's name: its owner, its comment
    /// and its per-role settings.
    pub(crate) fn move_database_attachments(&mut self, old: &str, new: &str) {
        self.move_object_owner(NonTableKind::Database, old, new);
        let comment = crate::CommentTarget::Database {
            name: String::from(old),
        };
        if let Some(text) = self.comments.make_mut().remove(&comment) {
            let to = crate::CommentTarget::Database {
                name: String::from(new),
            };
            self.comments.make_mut().insert(to, text);
        }
        if let Some(c) = self.mysql_collations.make_mut().remove(old) {
            self.set_mysql_database_collation(new, Some(c));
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
    }

    /// A dropped database, with its number and its schemas.
    pub fn forget_created_database(&mut self, name: &str) -> bool {
        self.forget_oid(OidClass::Database, name);
        self.forget_database_schemas(name);
        self.forget_database_routines(name);
        self.mysql_collations.make_mut().remove(name);
        self.created_databases.make_mut().remove(name)
    }

    /// The collation a MySQL database was given, `None` for the server's.
    #[must_use]
    pub fn mysql_database_collation(&self, name: &str) -> Option<&str> {
        self.mysql_collations.get(name).map(String::as_str)
    }

    pub fn set_mysql_database_collation(&mut self, name: &str, collation: Option<String>) {
        let all = self.mysql_collations.make_mut();
        match collation {
            Some(c) => all.insert(String::from(name), c),
            None => all.remove(name),
        };
    }

    /// The functions, aggregates and types of database `db`: function and
    /// aggregate keys first, then each type's key and kind.
    fn database_routines(
        &self,
        db: &str,
    ) -> (Vec<String>, Vec<String>, Vec<(String, NonTableKind)>) {
        let here = |name: &str| database_of(name) == Some(db);
        let functions = (self.functions.iter()).filter(|(_, f)| here(&f.name));
        let aggregates = (self.aggregates.iter()).filter(|(_, a)| here(&a.name));
        let types = (self.enum_types.keys().map(|k| (k, NonTableKind::EnumType)))
            .chain(
                self.composite_types
                    .keys()
                    .map(|k| (k, NonTableKind::CompositeType)),
            )
            .chain(
                self.domain_types
                    .keys()
                    .map(|k| (k, NonTableKind::DomainType)),
            )
            .filter(|(k, _)| here(k));
        (
            functions.map(|(k, _)| k.clone()).collect(),
            aggregates.map(|(k, _)| k.clone()).collect(),
            types.map(|(k, kind)| (k.clone(), kind)).collect(),
        )
    }

    /// The keys of database `db`'s operators.
    fn database_operators(&self, db: &str) -> Vec<crate::OperatorKey> {
        (self.user_operators.keys())
            .filter(|k| database_of(&k.0) == Some(db))
            .cloned()
            .collect()
    }

    /// A renamed database's functions, aggregates and types, under its new name.
    fn move_database_routines(&mut self, old: &str, new: &str) {
        let (functions, aggregates, types) = self.database_routines(old);
        for key in functions {
            self.move_function_to_database(&key, new);
        }
        for key in aggregates {
            let name = self.aggregates.get(&key).map(|a| {
                let (schema, bare) = split_key(&a.name);
                database_key(new, schema, bare)
            });
            if let Some(name) = name {
                self.rename_aggregate(&key, &name);
            }
        }
        for (key, _) in types {
            let (schema, bare) = split_key(&key);
            let to = database_key(new, schema, bare);
            self.rename_type(&key, &to);
        }
        for key in self.database_operators(old) {
            let (schema, bare) = split_key(&key.0);
            let to = (
                database_key(new, schema, bare),
                key.1.clone(),
                key.2.clone(),
            );
            self.rekey_user_operator(&key, to);
        }
    }

    /// A dropped database's functions, aggregates and types, with their
    /// numbers and owners.
    fn forget_database_routines(&mut self, db: &str) {
        let (functions, aggregates, types) = self.database_routines(db);
        for key in functions {
            self.drop_function_by_key(&key);
        }
        for key in aggregates {
            self.drop_aggregate(&key);
        }
        for (key, kind) in types {
            match kind {
                NonTableKind::EnumType => self.drop_enum_type(&key),
                NonTableKind::CompositeType => self.drop_composite_type(&key),
                _ => self.drop_domain_type(&key),
            };
            self.clear_object_owner(kind, &key);
        }
        for key in self.database_operators(db) {
            self.drop_user_operator(&key);
        }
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
