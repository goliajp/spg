//! A row constructor's `t.*` entry is every column of `t`, as in
//! PostgreSQL 18.6: `ROW(u.*, 1)` over `u (a, b)` is `ROW(u.a, u.b, 1)`,
//! three fields, and `ROW(u.*) IS NULL` is true for a row of NULLs. The
//! parser marks the entry ([`spg_sql::ast::ROW_STAR`]); here, with the
//! tables a statement reads in hand, it is expanded, and a comparison of
//! two rows it was in compared entry by entry. One whose columns are not
//! known here stays the whole row, as it was read before.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, SelectStatement, Statement, TableRef};
use spg_storage::Catalog;

/// The columns each FROM item a statement reads is named by.
type Scope = Vec<(String, Vec<String>)>;

/// Expand every row constructor's `t.*` in a SELECT, UPDATE or DELETE.
pub(crate) fn expand(cat: &Catalog, stmt: &mut Statement) {
    match stmt {
        Statement::Select(s) => select(cat, s, &[]),
        Statement::Update(u) => {
            let scope = target(cat, &u.table, u.alias.as_deref());
            let _ = crate::substitute::walk_update_exprs_mut(u, &mut |e| {
                expr(cat, e, &scope);
                Ok(())
            });
        }
        Statement::Delete(d) => {
            let scope = target(cat, &d.table, d.alias.as_deref());
            let _ = crate::substitute::walk_delete_exprs_mut(d, &mut |e| {
                expr(cat, e, &scope);
                Ok(())
            });
        }
        _ => {}
    }
}

/// [`expand`] over a view's body, which is stored expanded.
pub(crate) fn expand_select(cat: &Catalog, s: &mut SelectStatement) {
    select(cat, s, &[]);
}

fn target(cat: &Catalog, table: &str, alias: Option<&str>) -> Scope {
    let name = alias.unwrap_or_else(|| spg_sql::namespace::bare_of(table));
    columns_of(cat, table).map_or_else(Vec::new, |cols| alloc::vec![(String::from(name), cols)])
}

fn columns_of(cat: &Catalog, name: &str) -> Option<Vec<String>> {
    let t = cat.get(name)?;
    Some(t.schema().columns.iter().map(|c| c.name.clone()).collect())
}

/// A query's output names, when each has one.
fn outputs(q: &SelectStatement) -> Option<Vec<String>> {
    let named = |i: &spg_sql::ast::SelectItem| match i {
        spg_sql::ast::SelectItem::Expr { expr, alias } => alias
            .clone()
            .or_else(|| spg_sql::ast::figure_column_name(expr)),
        _ => None,
    };
    q.items.iter().map(named).collect()
}

/// What `t` names, as its FROM item lists it: a table's columns, a CTE's,
/// or a subquery's outputs when each has a name; `t (m, n)` renames them.
fn item(cat: &Catalog, t: &TableRef, ctes: &Scope) -> Option<(String, Vec<String>)> {
    let bare = spg_sql::namespace::bare_of(&t.name);
    let name = t.alias.clone().unwrap_or_else(|| String::from(bare));
    let mut cols = if let Some(q) = t.lateral_subquery.as_deref() {
        outputs(q)?
    } else if !crate::qualify::is_plain_relation_ref(t) {
        return None;
    } else if let Some((_, c)) = ctes.iter().find(|(n, _)| *n == t.name) {
        c.clone()
    } else {
        columns_of(cat, &t.name)?
    };
    for (c, renamed) in cols.iter_mut().zip(&t.unnest_column_aliases) {
        c.clone_from(renamed);
    }
    Some((name, cols))
}

fn select(cat: &Catalog, s: &mut SelectStatement, outer: &[(String, Vec<String>)]) {
    let ctes: Scope = (s.ctes.iter())
        .filter_map(|c| {
            let spg_sql::ast::CteBody::Select(q) = &c.body else {
                return None;
            };
            let cols = match c.column_overrides.as_slice() {
                [] => outputs(q)?,
                named => named.to_vec(),
            };
            Some((c.name.clone(), cols))
        })
        .collect();
    let mut scope: Scope = Vec::new();
    if let Some(from) = &s.from {
        let items = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
        scope.extend(items.filter_map(|t| item(cat, t, &ctes)));
    }
    // a name the statement's own FROM gives hides an outer one
    scope.extend(outer.iter().cloned());
    let _ = crate::substitute::walk_select_exprs_mut(s, &mut |e| {
        expr(cat, e, &scope);
        Ok(())
    });
}

fn expr(cat: &Catalog, e: &mut Expr, scope: &[(String, Vec<String>)]) {
    // first each row's entries, then the comparisons of rows, which come
    // ahead of their rows in the walk
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |n| {
            if let Expr::FunctionCall { name, args, .. } = n
                && name.eq_ignore_ascii_case("row")
                && args.iter().any(spg_sql::ast::is_row_star)
            {
                *args = args.drain(..).flat_map(|a| entry(a, scope)).collect();
            }
            Ok(())
        },
        &mut |sub| {
            select(cat, sub, scope);
            Ok(())
        },
    );
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |n| {
            let each = match n {
                Expr::Binary { lhs, op, rhs } => row_args(lhs)
                    .zip(row_args(rhs))
                    .and_then(|(l, r)| spg_sql::ast::row_comparison(l, *op, r)),
                _ => None,
            };
            if let Some(each) = each {
                *n = each;
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
}

/// The entries of a `ROW(...)` call; `None` for anything else. Two rows
/// left compared are ones a `t.*` was in: the parser compared the others.
fn row_args(e: &Expr) -> Option<&[Expr]> {
    match e {
        Expr::FunctionCall { name, args, .. }
            if name.eq_ignore_ascii_case("row") && !args.iter().any(spg_sql::ast::is_row_star) =>
        {
            Some(args)
        }
        _ => None,
    }
}

/// A row entry as the fields it stands for: `t.*` as `t`'s columns where
/// `scope` names them, else the whole row `t`.
fn entry(a: Expr, scope: &[(String, Vec<String>)]) -> Vec<Expr> {
    if !spg_sql::ast::is_row_star(&a) {
        return alloc::vec![a];
    }
    let Expr::FunctionCall { mut args, .. } = a else {
        unreachable!("a row star is a call")
    };
    let whole = args.remove(0);
    let Expr::Column(c) = &whole else {
        return alloc::vec![whole];
    };
    match scope.iter().find(|(q, _)| q.eq_ignore_ascii_case(&c.name)) {
        Some((q, cols)) => cols
            .iter()
            .map(|col| {
                Expr::Column(ColumnName {
                    token: c.token,
                    qualifier: Some(q.clone()),
                    name: col.clone(),
                })
            })
            .collect(),
        None => alloc::vec![whole],
    }
}
