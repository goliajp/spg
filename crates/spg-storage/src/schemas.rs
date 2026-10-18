//! The schemas `CREATE SCHEMA` makes and the extensions `CREATE EXTENSION`
//! installs.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;

use crate::{Catalog, NonTableKind, OidClass, StorageError, is_builtin_schema};

impl Catalog {
    /// v7.17.0 Phase 1.6 — read-only handle to the user-created
    /// schema registry. Built-in schemas (`public`, `pg_catalog`,
    /// `information_schema`) are NOT included here; use
    /// [`schema_exists`](Self::schema_exists) for the full
    /// check.
    pub fn user_schemas(&self) -> &alloc::collections::BTreeSet<String> {
        &self.schemas
    }

    /// v7.17.0 Phase 1.6 — schema-name resolver. Returns true
    /// for built-in schemas + every user-CREATEd one. Used by
    /// CREATE SCHEMA collision checks and (future) by
    /// information_schema.schemata.
    pub fn schema_exists(&self, name: &str) -> bool {
        is_builtin_schema(name) || self.schemas.contains(name)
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
        if self.schemas.contains(&name) {
            if if_not_exists {
                return Ok(());
            }
            return Err(StorageError::Corrupt(format!(
                "schema \"{name}\" already exists"
            )));
        }
        self.assign_oid(OidClass::Schema, &name);
        self.schemas.make_mut().insert(name);
        Ok(())
    }

    /// A schema under a new name, keeping its oid, owner and grants, the
    /// default privileges set for it and the extensions installed in it.
    /// Its objects are the caller's to move.
    pub fn rename_schema(&mut self, old: &str, new: &str) -> Result<(), StorageError> {
        if !self.schemas.make_mut().remove(old) {
            return Err(StorageError::Corrupt(format!(
                "schema \"{old}\" does not exist"
            )));
        }
        self.schemas.make_mut().insert(String::from(new));
        self.move_oid(OidClass::Schema, old, new);
        if let Some(acl) = self.schema_acls.make_mut().remove(old) {
            self.schema_acls.make_mut().insert(String::from(new), acl);
        }
        self.move_object_owner(NonTableKind::Schema, old, new);
        self.move_schema_default_acls(old, new);
        self.rename_published_schema(old, new);
        if self.extensions.values().any(|s| s == old) {
            for s in self
                .extensions
                .make_mut()
                .values_mut()
                .filter(|s| *s == old)
            {
                *s = String::from(new);
            }
        }
        Ok(())
    }

    /// v7.17.0 Phase 1.6 — drop a user-created schema. Returns
    /// true if a schema was removed. Built-in names always
    /// return false (cannot be dropped). Tables that previously
    /// used the schema as a prefix keep their bare name and stay
    /// queryable — this is the "prefix routing, not isolation"
    /// posture documented in v7.17 Phase 1.6.
    pub fn drop_schema(&mut self, name: &str) -> Result<bool, StorageError> {
        if is_builtin_schema(name) {
            return Err(StorageError::Corrupt(format!(
                "schema {name:?} is built-in and cannot be dropped"
            )));
        }
        let removed = self.schemas.make_mut().remove(name);
        if removed {
            self.forget_schema(name);
            self.forget_published_schema(name);
            self.forget_oid(OidClass::Schema, name);
        }
        Ok(removed)
    }

    /// 8.0.3 — the installed extensions, name → schema.
    #[must_use]
    pub fn extensions(&self) -> &BTreeMap<String, String> {
        &self.extensions
    }

    /// 8.0.3 — record an installed extension; `false` when it already was.
    pub fn install_extension(&mut self, name: &str, schema: &str) -> bool {
        if self.extensions.contains_key(name) {
            return false;
        }
        self.mark_nontable_dirty(NonTableKind::Extension, name);
        self.assign_oid(OidClass::Extension, name);
        self.extensions
            .make_mut()
            .insert(String::from(name), String::from(schema));
        true
    }

    /// 8.0.3 — remove an installed extension; `false` when it was not.
    pub fn uninstall_extension(&mut self, name: &str) -> bool {
        self.mark_nontable_dirty(NonTableKind::Extension, name);
        let gone = self.extensions.make_mut().remove(name).is_some();
        if gone {
            self.forget_oid(OidClass::Extension, name);
        }
        gone
    }
}
