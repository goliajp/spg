//! The columns a query reads, where the type of every one is certain.

use alloc::rc::Rc;
use alloc::vec::Vec;

use spg_sql::ast::{CteBody, Expr, SelectItem, SelectStatement, TableRef};
use spg_storage::ColumnSchema;

use super::Ctes;
use crate::Engine;
use crate::describe::Typing;

impl Engine {
    /// The columns of `items`, each also under its item's name, then
    /// `outer`, where the type of every one is certain.
    pub(super) fn scope<'t>(
        &self,
        items: impl Iterator<Item = &'t TableRef> + Clone,
        outer: &Rc<[ColumnSchema]>,
        ctes: &Ctes<'_>,
    ) -> Option<Rc<[ColumnSchema]>> {
        let cat = self.active_catalog();
        if !items.clone().all(|t| self.certain(t, ctes, 0)) {
            return None;
        }
        let (mut cols, mut copies) = (Vec::new(), Vec::new());
        for t in items {
            let q = (t.alias.as_deref()).unwrap_or(spg_sql::namespace::bare_of(&t.name));
            let own = crate::describe::relation_columns(t, cat, Typing::Static, ctes, 0);
            for c in own.unwrap_or_default() {
                copies.push(ColumnSchema {
                    name: alloc::format!("{q}.{}", c.name),
                    ..c.clone()
                });
                cols.push(c);
            }
        }
        if cols.is_empty() {
            return Some(Rc::clone(outer));
        }
        cols.extend(copies);
        cols.extend_from_slice(outer);
        Some(cols.into())
    }

    /// Whether every column of `t` has a type known from what is stored: a
    /// table, a view, or a query of columns, casts and operators over those.
    fn certain(&self, t: &TableRef, ctes: &Ctes<'_>, depth: usize) -> bool {
        if depth > 16 {
            return false;
        }
        let cat = self.active_catalog();
        let query = |q: &SelectStatement, ctes: &Ctes<'_>| {
            let mut seen: Ctes = q.ctes.iter().collect();
            seen.extend(ctes);
            // a column of no item of its own is a LATERAL one's, typed elsewhere
            let own = crate::row_stars::from_scope(cat, q, &crate::row_stars::ctes_of(q));
            q.unions.is_empty()
                && tables(q).all(|t| self.certain(t, &seen, depth + 1))
                && q.items.iter().all(|i| match i {
                    SelectItem::Expr { expr, .. } => {
                        plain(expr)
                            && own
                                .as_ref()
                                .is_some_and(|o| crate::row_stars::resolves(expr, &[o]))
                    }
                    _ => true,
                })
        };
        if let Some(q) = t.lateral_subquery.as_deref() {
            return query(q, ctes);
        }
        if let Some(args) = &t.generate_series_args {
            let mut fixed = true;
            for a in args {
                crate::describe::walk_expr(a, &mut |n| {
                    fixed &= matches!(n, Expr::Literal(_) | Expr::Cast { .. } | Expr::Unary { .. });
                });
            }
            return fixed;
        }
        if !t.names_a_relation() {
            return false;
        }
        if let Some(c) = (ctes.iter()).find(|c| !t.qualified && c.name == t.name) {
            return match &c.body {
                _ if c.view.is_some() => true,
                CteBody::Select(q) => !c.recursive && query(q, ctes),
                _ => false,
            };
        }
        cat.get_written(&t.name, t.qualified).is_some() || cat.has_view(&t.name)
    }
}

pub(super) fn tables(s: &SelectStatement) -> impl Iterator<Item = &TableRef> + Clone {
    (s.from.iter())
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
}

/// Whether `e`'s type follows from its columns' through operators and a few
/// common calls.
pub(super) fn plain(e: &Expr) -> bool {
    const CALLS: [&str; 9] = [
        "count_star",
        "count",
        "sum",
        "min",
        "max",
        "avg",
        "length",
        "lower",
        "upper",
    ];
    let mut ok = true;
    crate::describe::walk_expr(e, &mut |n| {
        ok &= match n {
            Expr::Cast { .. }
            | Expr::Literal(_)
            | Expr::Column(_)
            | Expr::Binary { .. }
            | Expr::Unary { .. }
            | Expr::Case { .. }
            | Expr::IsNull { .. } => true,
            Expr::FunctionCall { name, .. } => CALLS.iter().any(|c| c.eq_ignore_ascii_case(name)),
            _ => false,
        };
    });
    ok
}
