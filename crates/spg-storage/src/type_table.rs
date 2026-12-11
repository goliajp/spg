//! The user-type tables, read by stored key.

use alloc::borrow::Cow;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::{Catalog, CompositeDef, DomainDef, EnumDef};

mod type_tables_mark;
pub use type_tables_mark::{SchemaMark, TypeTablesMark};

/// A user-type table, as the session's database sees it. A key written
/// with `public` (`public\0t`, as a deparse or a bound cast spells a
/// `public` type the search path would read as another) finds the type
/// stored under its bare name; a key without a database finds this
/// database's type, and a listing holds this database's types alone.
#[derive(Debug, Clone)]
pub struct TypeTable<'a, T>(
    pub(crate) &'a BTreeMap<String, T>,
    pub(crate) Option<String>,
);

impl<'a, T> TypeTable<'a, T> {
    fn key<'k>(&self, key: &'k str) -> Cow<'k, str> {
        Catalog::in_database(self.1.as_deref(), stored_type_key(key))
    }

    fn here(&self, key: &str) -> bool {
        spg_sql::namespace::database_of(key) == self.1.as_deref()
    }

    #[must_use]
    pub fn get<Q: AsRef<str> + ?Sized>(&self, key: &Q) -> Option<&'a T> {
        self.0.get(self.key(key.as_ref()).as_ref())
    }

    #[must_use]
    pub fn contains_key<Q: AsRef<str> + ?Sized>(&self, key: &Q) -> bool {
        self.0.contains_key(self.key(key.as_ref()).as_ref())
    }

    // the table's own lifetime, which a borrow of a temporary lacks
    pub fn iter(&self) -> alloc::vec::IntoIter<(&'a String, &'a T)> {
        let all = self.0.iter().filter(|(k, _)| self.here(k));
        all.collect::<Vec<_>>().into_iter()
    }

    pub fn keys(&self) -> alloc::vec::IntoIter<&'a String> {
        self.iter().map(|(k, _)| k).collect::<Vec<_>>().into_iter()
    }

    pub fn values(&self) -> alloc::vec::IntoIter<&'a T> {
        self.iter().map(|(_, v)| v).collect::<Vec<_>>().into_iter()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.iter().len() == 0
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.iter().len()
    }
}

impl<'a, T> IntoIterator for TypeTable<'a, T> {
    type Item = (&'a String, &'a T);
    type IntoIter = alloc::vec::IntoIter<(&'a String, &'a T)>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a, T> IntoIterator for &TypeTable<'a, T> {
    type Item = (&'a String, &'a T);
    type IntoIter = alloc::vec::IntoIter<(&'a String, &'a T)>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// A table of objects a database owns by name alone (its extensions), as
/// the session's database sees it: a name finds this database's, and a
/// listing holds this database's under their own names.
#[derive(Debug, Clone)]
pub struct LocalTable<'a, T>(
    pub(crate) &'a BTreeMap<String, T>,
    pub(crate) Option<String>,
);

impl<'a, T> LocalTable<'a, T> {
    fn key<'k>(&self, name: &'k str) -> Cow<'k, str> {
        match self.1.as_deref() {
            None => Cow::Borrowed(name),
            Some(db) => Cow::Owned(alloc::format!("{db}{}{name}", spg_sql::namespace::SEP)),
        }
    }

    #[must_use]
    pub fn get(&self, name: &str) -> Option<&'a T> {
        self.0.get(self.key(name).as_ref())
    }

    #[must_use]
    pub fn contains_key(&self, name: &str) -> bool {
        self.0.contains_key(self.key(name).as_ref())
    }

    pub fn iter(&self) -> alloc::vec::IntoIter<(&'a str, &'a T)> {
        let db = self.1.as_deref();
        let here = |k: &'a String| match (k.split_once(spg_sql::namespace::SEP), db) {
            (None, None) => Some(k.as_str()),
            (Some((d, name)), Some(db)) if d == db => Some(name),
            _ => None,
        };
        let all = self.0.iter().filter_map(|(k, v)| Some((here(k)?, v)));
        all.collect::<Vec<_>>().into_iter()
    }

    pub fn keys(&self) -> alloc::vec::IntoIter<&'a str> {
        self.iter().map(|(k, _)| k).collect::<Vec<_>>().into_iter()
    }

    pub fn values(&self) -> alloc::vec::IntoIter<&'a T> {
        self.iter().map(|(_, v)| v).collect::<Vec<_>>().into_iter()
    }
}

impl<'a, T> IntoIterator for &LocalTable<'a, T> {
    type Item = (&'a str, &'a T);
    type IntoIter = alloc::vec::IntoIter<(&'a str, &'a T)>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T> core::ops::Index<&str> for LocalTable<'_, T> {
    type Output = T;

    fn index(&self, name: &str) -> &T {
        self.get(name).expect("a name this table holds")
    }
}

/// The key a user type is stored under, for a key written with `public`.
#[must_use]
pub fn stored_type_key(key: &str) -> &str {
    let sep = spg_sql::namespace::SEP;
    key.strip_prefix(spg_sql::namespace::PUBLIC)
        .and_then(|rest| rest.strip_prefix(sep))
        .filter(|bare| !bare.contains(sep))
        .unwrap_or(key)
}

impl Catalog {
    /// v7.17.0 Phase 1.4 — read-only handle to user-defined ENUM
    /// catalog.
    #[must_use]
    pub fn enum_types(&self) -> TypeTable<'_, EnumDef> {
        TypeTable(&self.enum_types, self.names().database.clone())
    }

    /// v7.17.0 Phase 1.5 — read-only handle to DOMAIN catalog.
    #[must_use]
    pub fn domain_types(&self) -> TypeTable<'_, DomainDef> {
        TypeTable(&self.domain_types, self.names().database.clone())
    }

    /// v7.37.42-T2 ζ-B — read-only handle to user-defined COMPOSITE
    /// catalog. Used by the engine to resolve
    /// `ColumnSchema.user_composite_type` lookups + by
    /// information_schema-style introspection.
    #[must_use]
    pub fn composite_types(&self) -> TypeTable<'_, CompositeDef> {
        TypeTable(&self.composite_types, self.names().database.clone())
    }
}
