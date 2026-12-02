//! The levels of FROM items around an expression, and whether two written
//! names reach one relation.

use alloc::vec::Vec;

use spg_sql::namespace::is_qualified;
use spg_storage::Catalog;

use super::Scope;

/// The levels around an expression, innermost last.
#[derive(Clone)]
pub(super) struct Scopes<'a> {
    pub(super) levels: Vec<Scope>,
    pub(super) cat: &'a Catalog,
}

impl Scopes<'_> {
    /// Are two written names one relation, when both name one?
    pub(super) fn same_relation(&self, a: &str, b: &str) -> Option<bool> {
        let found = |n: &str| {
            let qualified = is_qualified(n);
            let n = n.strip_prefix("public\0").unwrap_or(n);
            let table = self.cat.get_written(n, qualified);
            let view = || self.cat.view_written(n, qualified);
            table
                .map(|t| core::ptr::from_ref(t).cast::<()>())
                .or_else(|| view().map(|v| core::ptr::from_ref(v).cast()))
        };
        match (found(a)?, found(b)) {
            (a, Some(b)) => Some(a == b),
            // one reached through the path is not in a `public` without it
            (_, None) => (spg_sql::namespace::schema_of(b) == "public").then_some(false),
        }
    }
}
