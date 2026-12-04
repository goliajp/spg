//! The schemas `CREATE SCHEMA` makes and the extensions `CREATE EXTENSION`
//! installs.

mod extensions;

use alloc::borrow::Cow;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::{Catalog, NonTableKind, OidClass, StorageError, is_builtin_schema};

impl Catalog {
    /// 9.2.0 — the key the schema `name` is kept under in the session's
    /// database: the name itself in the datadir's own, `db\0name` in one
    /// `CREATE DATABASE` made, as each database has schemas of its own.
    /// Its ACL, owner and number are kept under the same key.
    #[must_use]
    pub fn schema_key<'a>(&self, name: &'a str) -> Cow<'a, str> {
        self.db_local_key(name)
    }

    /// The key an object a database owns by its name alone (a schema, an
    /// event trigger, a publication, an extension) has in the session's:
    /// the name in the datadir's own database, `db\0name` in another.
    #[must_use]
    pub fn db_local_key<'a>(&self, name: &'a str) -> Cow<'a, str> {
        match self.names().database.as_deref() {
            None => Cow::Borrowed(name),
            Some(db) => Cow::Owned(format!("{db}{}{name}", spg_sql::namespace::SEP)),
        }
    }

    /// The name a [`Self::db_local_key`] stands for when it is the session
    /// database's.
    #[must_use]
    pub fn local_name<'k>(&self, key: &'k str) -> Option<&'k str> {
        match (
            key.split_once(spg_sql::namespace::SEP),
            self.names().database.as_deref(),
        ) {
            (None, None) => Some(key),
            (Some((d, name)), Some(db)) if d == db => Some(name),
            _ => None,
        }
    }

    /// The number of the schema `name` made in the session's database.
    #[must_use]
    pub fn schema_oid(&self, name: &str) -> Option<u32> {
        self.oid_of(OidClass::Schema, self.schema_key(name).as_ref())
    }

    /// Record `role` as the owner of the schema `name` in the session's
    /// database.
    pub fn set_schema_owner(&mut self, name: &str, role: &str) {
        let key = self.schema_key(name).into_owned();
        self.set_object_owner(NonTableKind::Schema, &key, role);
    }

    /// Whether the object keyed `key` is in the schema `schema` of the
    /// session's database: a schema's name alone also matches another
    /// database's schema of that name.
    #[must_use]
    pub fn in_schema_here(&self, key: &str, schema: &str) -> bool {
        spg_sql::namespace::schema_of(key) == schema && self.in_current_database(key)
    }

    /// 9.2.0 — the key of the relation a statement's written name reaches,
    /// as a trigger or a rule records its table: a database's own keys
    /// carry its name, so a written name matches one only once resolved.
    #[must_use]
    pub fn stored_relation_key(&self, written: &str) -> String {
        if let Some(t) = self.get(written) {
            return t.schema().name.clone();
        }
        if spg_sql::namespace::is_qualified(written) {
            return self.in_this_database(written).into_owned();
        }
        self.path_key(written)
            .unwrap_or_else(|| self.in_this_database(written).into_owned())
    }

    /// The schema a [`Self::schema_key`] names, without its database.
    #[must_use]
    pub fn schema_name_of_key(key: &str) -> &str {
        key.rsplit(spg_sql::namespace::SEP).next().unwrap_or(key)
    }

    /// The schemas `CREATE SCHEMA` made in the session's database, by name.
    /// Built-in schemas (`public`, `pg_catalog`, `information_schema`)
    /// are not among them; [`schema_exists`](Self::schema_exists) knows
    /// those too.
    #[must_use]
    pub fn user_schemas(&self) -> Vec<String> {
        (self.schemas.iter())
            .filter_map(|k| self.local_name(k).map(String::from))
            .collect()
    }

    /// Whether `name` is a built-in schema or one made in the session's
    /// database.
    pub fn schema_exists(&self, name: &str) -> bool {
        // `pg_temp` is the session's temporary namespace, whatever its number
        is_builtin_schema(name)
            || name == "pg_temp"
            || self.schemas.contains(self.schema_key(name).as_ref())
    }

    /// v7.17.0 Phase 1.6 — register a new schema. Errors if the
    /// name already exists and `if_not_exists=false`. Built-in
    /// names cannot be redeclared.
    pub fn create_schema(&mut self, name: String, if_not_exists: bool) -> Result<(), StorageError> {
        if is_builtin_schema(&name) {
            if if_not_exists {
                return Ok(());
            }
            return Err(StorageError::Corrupt(format!(
                "schema {name:?} is built-in and cannot be redeclared"
            )));
        }
        let key = self.schema_key(&name).into_owned();
        if self.schemas.contains(&key) {
            if if_not_exists {
                return Ok(());
            }
            return Err(StorageError::Corrupt(format!(
                "schema \"{name}\" already exists"
            )));
        }
        self.assign_oid(OidClass::Schema, &key);
        self.schemas.make_mut().insert(key);
        Ok(())
    }

    /// A schema under a new name, keeping its oid, owner and grants, the
    /// default privileges set for it and the extensions installed in it.
    /// Its objects are the caller's to move.
    pub fn rename_schema(&mut self, old: &str, new: &str) -> Result<(), StorageError> {
        let (from, to) = (
            self.schema_key(old).into_owned(),
            self.schema_key(new).into_owned(),
        );
        if !self.schemas.make_mut().remove(&from) {
            return Err(StorageError::Corrupt(format!(
                "schema \"{old}\" does not exist"
            )));
        }
        self.schemas.make_mut().insert(to.clone());
        self.move_schema_key(&from, &to);
        self.move_schema_default_acls(old, new);
        self.rename_published_schema(old, new);
        let here: Vec<String> = (self.extensions().iter())
            .filter(|(_, s)| *s == old)
            .map(|(e, _)| self.db_local_key(e).into_owned())
            .collect();
        for key in here {
            self.extensions.make_mut().insert(key, String::from(new));
        }
        Ok(())
    }

    /// The number, grants and owner kept under schema key `from`, now
    /// under `to`.
    fn move_schema_key(&mut self, from: &str, to: &str) {
        self.move_oid(OidClass::Schema, from, to);
        if let Some(acl) = self.schema_acls.make_mut().remove(from) {
            self.schema_acls.make_mut().insert(String::from(to), acl);
        }
        self.move_object_owner(NonTableKind::Schema, from, to);
    }

    /// v7.17.0 Phase 1.6 — drop a user-created schema. Returns
    /// true if a schema was removed. Built-in names always
    /// return false (cannot be dropped).
    pub fn drop_schema(&mut self, name: &str) -> Result<bool, StorageError> {
        if is_builtin_schema(name) {
            return Err(StorageError::Corrupt(format!(
                "schema {name:?} is built-in and cannot be dropped"
            )));
        }
        let key = self.schema_key(name).into_owned();
        let removed = self.schemas.make_mut().remove(&key);
        if removed {
            self.forget_schema(&key);
            self.forget_default_acls(|schema| schema == key);
            self.forget_published_schema(name);
            self.forget_oid(OidClass::Schema, &key);
        }
        Ok(removed)
    }

    /// 9.2.0 — a dropped database's schemas, with their grants, owners
    /// and numbers; `public`'s grants and owner there too.
    pub(crate) fn forget_database_schemas(&mut self, db: &str) {
        let prefix = format!("{db}{}", spg_sql::namespace::SEP);
        let keys: Vec<String> = (self.schemas.iter())
            .chain(self.schema_acls.keys())
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        for key in keys {
            self.schemas.make_mut().remove(&key);
            self.forget_schema(&key);
            self.forget_oid(OidClass::Schema, &key);
        }
        self.forget_default_acls(|schema| schema.starts_with(&prefix));
        self.forget_database_event_triggers(&prefix);
        self.forget_database_publications(&prefix);
        self.forget_database_extensions(&prefix);
        self.forget_database_builtin_acls(db);
        self.forget_database_large_objects(db);
    }

    /// 9.2.0 — the schemas of database `old`, now of `new`.
    pub(crate) fn move_database_schemas(&mut self, old: &str, new: &str) {
        let sep = spg_sql::namespace::SEP;
        let prefix = format!("{old}{sep}");
        let keys: Vec<String> = (self.schemas.iter())
            .chain(self.schema_acls.keys())
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        for from in keys {
            let to = format!("{new}{sep}{}", &from[prefix.len()..]);
            if self.schemas.make_mut().remove(&from) {
                self.schemas.make_mut().insert(to.clone());
            }
            self.move_schema_key(&from, &to);
        }
        let to_new = |schema: &str| {
            schema
                .strip_prefix(&prefix)
                .map(|s| format!("{new}{sep}{s}"))
        };
        self.rekey_default_acls(to_new);
        self.move_database_event_triggers(&prefix, &format!("{new}{sep}"));
        self.move_database_publications(&prefix, &format!("{new}{sep}"));
        self.move_database_extensions(&prefix, &format!("{new}{sep}"));
        self.move_database_builtin_acls(old, new);
        self.move_database_large_objects(old, new);
    }
}
