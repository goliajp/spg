//! The outputs of a FROM subquery nothing reads.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal, SelectItem, SelectStatement, TableRef};
use spg_storage::Catalog;

use super::safe;

/// Each output of a FROM subquery of `s` that nothing outside it reads,
/// as NULL: PostgreSQL drops such an output before it plans, so
/// `SELECT count(*) FROM t, LATERAL (SELECT 1/0 AS y) l` counts. Only an
/// output [`safe`] passes is dropped here, and any column name `s` mentions
/// outside the subquery is taken as read.
pub(crate) fn drop_unread_outputs(cat: &Catalog, s: &mut SelectStatement) {
    // an output only another unread one reads goes next
    if (s.items.iter()).all(|i| matches!(i, SelectItem::Expr { .. })) {
        while drop_once(cat, s) {}
    }
    for q in from_items(s).filter_map(|t| t.lateral_subquery.as_deref_mut()) {
        drop_unread_outputs(cat, q);
        for (_, b) in &mut q.unions {
            drop_unread_outputs(cat, b);
        }
    }
}

fn from_items(s: &mut SelectStatement) -> impl Iterator<Item = &mut TableRef> {
    (s.from.iter_mut()).flat_map(|f| {
        core::iter::once(&mut f.primary).chain(f.joins.iter_mut().map(|j| &mut j.table))
    })
}

/// The columns `s` names, outside its FROM subqueries and then in each of them.
fn names_read(s: &mut SelectStatement) -> (Vec<String>, Vec<Vec<String>>) {
    let mut named = |s: &mut SelectStatement| {
        let mut out = Vec::new();
        let _ = crate::substitute::walk_select_exprs_mut(s, &mut |e| {
            column_names(e, &mut out);
            Ok(())
        });
        out
    };
    let mut queries: Vec<_> = from_items(s).map(|t| t.lateral_subquery.take()).collect();
    let outside = named(s);
    let inside = (queries.iter_mut())
        .map(|q| q.as_deref_mut().map(&mut named).unwrap_or_default())
        .collect();
    for (t, q) in from_items(s).zip(queries) {
        t.lateral_subquery = q;
    }
    (outside, inside)
}

/// One pass of [`drop_unread_outputs`]; whether it dropped any.
fn drop_once(cat: &Catalog, s: &mut SelectStatement) -> bool {
    let (outside, inside) = names_read(s);
    let outer_cols = crate::describe::columns::named(cat, s).into_owned();
    let outer =
        crate::row_stars::from_scope(cat, s, &crate::row_stars::ctes_of(s)).unwrap_or_default();
    let mut dropped = false;
    let Some(from) = &mut s.from else {
        return false;
    };
    // a NATURAL join reads every name both sides share (USING is a condition by now)
    if from.joins.iter().any(|j| j.natural) {
        return false;
    }
    let joined = from.joins.iter_mut().map(|j| &mut j.table);
    for (at, t) in (core::iter::once(&mut from.primary).chain(joined)).enumerate() {
        // another FROM item's subquery may read this one's outputs
        let elsewhere = (inside.iter().enumerate()).filter(|(i, _)| *i != at);
        let named: Vec<&String> = outside
            .iter()
            .chain(elsewhere.flat_map(|(_, n)| n))
            .collect();
        let alias = t.alias.clone();
        // `s (x)` names the outputs anew
        let renamed = t.unnest_column_aliases.clone();
        let lateral = t.lateral;
        let Some(q) = t.lateral_subquery.as_deref_mut() else {
            continue;
        };
        // a whole-row reference reads every output
        let whole = alias.as_ref().is_some_and(|a| named.contains(&a));
        // UNION ALL's branches each give the output; any other set operation compares them
        let branches = || core::iter::once(&*q).chain(q.unions.iter().map(|(_, b)| b));
        let shaped = branches().any(|b| {
            b.distinct
                || !b.distinct_on.is_empty()
                || !b.order_by.is_empty()
                || b.group_by.is_some()
        }) || q
            .unions
            .iter()
            .any(|(k, _)| *k != spg_sql::ast::UnionKind::All);
        if whole || shaped {
            continue;
        }
        // each branch's own FROM, then a LATERAL one's other items, name what it may read
        let others: crate::row_stars::Scope = (outer.iter())
            .filter(|(n, _)| lateral && alias.as_deref() != Some(n.as_str()))
            .cloned()
            .collect();
        let scopes: Vec<Option<crate::row_stars::Scope>> = branches()
            .map(|b| crate::row_stars::from_scope(cat, b, &crate::row_stars::ctes_of(b)))
            .collect();
        let cols_of = |b: &SelectStatement| {
            let mut cols = crate::describe::columns::named(cat, b).into_owned();
            cols.extend_from_slice(&outer_cols);
            cols
        };
        let literal = |e: &SelectItem| {
            matches!(
                e,
                SelectItem::Expr {
                    expr: Expr::Literal(_),
                    ..
                }
            )
        };
        let plain_in_all = |i: usize| {
            branches()
                .zip(&scopes)
                .all(|(b, own)| match (b.items.get(i), own) {
                    (Some(SelectItem::Expr { expr, .. }), Some(own)) => {
                        safe(cat, expr, &[own, &others], &cols_of(b))
                    }
                    _ => false,
                })
        };
        let unread: Vec<usize> = (0..q.items.len())
            .filter(|&i| {
                let SelectItem::Expr { expr, alias } = &q.items[i] else {
                    return false;
                };
                let name = (renamed.get(i).cloned())
                    .or_else(|| alias.clone())
                    .or_else(|| spg_sql::ast::figure_column_name(expr));
                // an output with no name of its own is PostgreSQL's `?column?`
                let n = name.unwrap_or_else(|| String::from("?column?"));
                let read = named.iter().any(|m| m.eq_ignore_ascii_case(&n));
                !read && !branches().all(|b| b.items.get(i).is_some_and(literal)) && plain_in_all(i)
            })
            .collect();
        dropped |= !unread.is_empty();
        let null_out = |b: &mut SelectStatement| {
            for &i in &unread {
                if let Some(SelectItem::Expr { expr, .. }) = b.items.get_mut(i) {
                    *expr = Expr::Literal(Literal::Null);
                }
            }
        };
        null_out(q);
        for (_, b) in &mut q.unions {
            null_out(b);
        }
    }
    dropped
}

fn column_names(e: &mut Expr, out: &mut Vec<String>) {
    let out = core::cell::RefCell::new(out);
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |n| {
            if let Expr::Column(c) = n {
                // `l.y` reads `y`; a bare `l` is the whole row `l`
                out.borrow_mut().push(c.name.clone());
            }
            Ok(())
        },
        &mut |sub| {
            let _ = crate::substitute::walk_select_exprs_mut(sub, &mut |e| {
                column_names(e, &mut out.borrow_mut());
                Ok(())
            });
            Ok(())
        },
    );
}
