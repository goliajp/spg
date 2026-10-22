//! The extensions installed in each database, by name, with the schema
//! each is in, its number and its owner.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::{Catalog, NonTableKind, OidClass};

impl Catalog {
    /// 8.0.3 — the extensions installed in the session's database, name → schema.
    #[must_use]
    pub fn extensions(&self) -> crate::LocalTable<'_, String> {
        crate::LocalTable(&self.extensions, self.names().database.clone())
    }

    /// The number of the session database's extension `name`.
    #[must_use]
    pub fn extension_oid(&self, name: &str) -> Option<u32> {
        self.oid_of(OidClass::Extension, self.db_local_key(name).as_ref())
    }

    /// The owner of the session database's extension `name`.
    #[must_use]
    pub fn extension_owner(&self, name: &str) -> Option<&str> {
        self.object_owner(NonTableKind::Extension, self.db_local_key(name).as_ref())
    }

    /// Record (or with `None` clear) the owner of the session database's extension `name`.
    pub fn set_extension_owner(&mut self, name: &str, role: Option<&str>) {
        let key = self.db_local_key(name).into_owned();
        match role {
            Some(role) => self.set_object_owner(NonTableKind::Extension, &key, role),
            None => self.clear_object_owner(NonTableKind::Extension, &key),
        }
    }

    /// Whether another database has `name` installed in a schema called `schema`,
    /// whose types share their numbers with this one's.
    #[must_use]
    pub fn extension_installed_elsewhere(&self, name: &str, schema: &str) -> bool {
        let here = self.db_local_key(name);
        let bare = |k: &str| k.rsplit(spg_sql::namespace::SEP).next().unwrap_or(k) == name;
        (self.extensions.iter()).any(|(k, s)| *k != here && bare(k) && s == schema)
    }

    /// 8.0.3 — record an installed extension; `false` when it already was.
    pub fn install_extension(&mut self, name: &str, schema: &str) -> bool {
        let key = self.db_local_key(name).into_owned();
        if self.extensions.contains_key(&key) {
            return false;
        }
        self.mark_nontable_dirty(NonTableKind::Extension, &key);
        self.assign_oid(OidClass::Extension, &key);
        self.extensions.make_mut().insert(key, String::from(schema));
        true
    }

    /// 8.0.3 — remove an installed extension; `false` when it was not.
    pub fn uninstall_extension(&mut self, name: &str) -> bool {
        let key = self.db_local_key(name).into_owned();
        self.mark_nontable_dirty(NonTableKind::Extension, &key);
        let gone = self.extensions.make_mut().remove(&key).is_some();
        if gone {
            self.forget_oid(OidClass::Extension, &key);
        }
        gone
    }

    /// A dropped database's extensions (keys starting `prefix`), with their
    /// numbers and owners.
    pub(crate) fn forget_database_extensions(&mut self, prefix: &str) {
        let gone: Vec<String> = (self.extensions.keys())
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect();
        for key in gone {
            self.extensions.make_mut().remove(&key);
            self.forget_oid(OidClass::Extension, &key);
            self.clear_object_owner(NonTableKind::Extension, &key);
        }
    }

    /// A renamed database's extensions, from keys starting `old` to `new`.
    pub(crate) fn move_database_extensions(&mut self, old: &str, new: &str) {
        let moved: Vec<String> = (self.extensions.keys())
            .filter(|k| k.starts_with(old))
            .cloned()
            .collect();
        for from in moved {
            let to = format!("{new}{}", &from[old.len()..]);
            let schema = self.extensions.make_mut().remove(&from).expect("listed");
            self.extensions.make_mut().insert(to.clone(), schema);
            self.move_oid(OidClass::Extension, &from, &to);
            if let Some(owner) = self.object_owner(NonTableKind::Extension, &from) {
                let owner = String::from(owner);
                self.clear_object_owner(NonTableKind::Extension, &from);
                self.set_object_owner(NonTableKind::Extension, &to, &owner);
            }
        }
    }
}
