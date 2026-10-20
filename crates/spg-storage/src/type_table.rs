//! The user-type tables, read by stored key.

use alloc::collections::{BTreeMap, btree_map};
use alloc::string::String;
use core::ops::Deref;

use crate::{Catalog, CompositeDef, DomainDef, EnumDef};

/// A user-type table. A key written with `public` (`public\0t`, as a
/// deparse or a bound cast spells a `public` type the search path would
/// read as another) finds the type stored under its bare name.
#[derive(Debug, Clone, Copy)]
pub struct TypeTable<'a, T>(&'a BTreeMap<String, T>);

impl<'a, T> TypeTable<'a, T> {
    #[must_use]
    pub fn get<Q: AsRef<str> + ?Sized>(&self, key: &Q) -> Option<&'a T> {
        self.0.get(stored_type_key(key.as_ref()))
    }

    #[must_use]
    pub fn contains_key<Q: AsRef<str> + ?Sized>(&self, key: &Q) -> bool {
        self.0.contains_key(stored_type_key(key.as_ref()))
    }

    // the table's own lifetime, which a deref through a temporary lacks
    pub fn iter(&self) -> btree_map::Iter<'a, String, T> {
        self.0.iter()
    }

    pub fn keys(&self) -> btree_map::Keys<'a, String, T> {
        self.0.keys()
    }

    pub fn values(&self) -> btree_map::Values<'a, String, T> {
        self.0.values()
    }
}

impl<'a, T> IntoIterator for TypeTable<'a, T> {
    type Item = (&'a String, &'a T);
    type IntoIter = btree_map::Iter<'a, String, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<'a, T> IntoIterator for &TypeTable<'a, T> {
    type Item = (&'a String, &'a T);
    type IntoIter = btree_map::Iter<'a, String, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<'a, T> Deref for TypeTable<'a, T> {
    type Target = BTreeMap<String, T>;

    fn deref(&self) -> &BTreeMap<String, T> {
        self.0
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
        TypeTable(&self.enum_types)
    }

    /// v7.17.0 Phase 1.5 — read-only handle to DOMAIN catalog.
    #[must_use]
    pub fn domain_types(&self) -> TypeTable<'_, DomainDef> {
        TypeTable(&self.domain_types)
    }

    /// v7.37.42-T2 ζ-B — read-only handle to user-defined COMPOSITE
    /// catalog. Used by the engine to resolve
    /// `ColumnSchema.user_composite_type` lookups + by
    /// information_schema-style introspection.
    #[must_use]
    pub fn composite_types(&self) -> TypeTable<'_, CompositeDef> {
        TypeTable(&self.composite_types)
    }
}
