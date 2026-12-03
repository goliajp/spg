//! The levels of FROM items around an expression, and whether two written
//! names reach one relation.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr};
use spg_sql::namespace::{bare_of, is_qualified};
use spg_storage::Catalog;

use super::Scope;

/// The levels around an expression, innermost last.
#[derive(Clone)]
pub(super) struct Scopes<'a> {
    pub(super) levels: Vec<Scope>,
    pub(super) cat: &'a Catalog,
    /// Whether a bare name is also that of an item around it, or may be
    /// read of an item it does not see.
    pub(super) item_named: &'a core::cell::Cell<bool>,
}

impl Scopes<'_> {
    pub(super) fn note_item_name(&self, c: &ColumnName) {
        let named = |s: &Scope| s.iter().any(|e| e.name.eq_ignore_ascii_case(&c.name));
        if c.qualifier.is_none() && self.levels.iter().any(named) {
            self.item_named.set(true);
        }
    }

    /// A name in an ON that does not see the items `unseen` of its query:
    /// one of them may have the column, or is the item named.
    pub(super) fn note_unseen_reads(&self, on: &Expr, unseen: [&[String]; 2]) {
        if unseen.iter().all(|u| u.is_empty()) {
            return;
        }
        crate::describe::walk_expr(on, &mut |n| {
            let Expr::Column(c) = n else { return };
            let read = |q: &String| unseen.iter().any(|u| u.iter().any(|i| i == bare_of(q)));
            if c.qualifier.as_ref().is_none_or(read) {
                self.item_named.set(true);
            }
        });
    }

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
