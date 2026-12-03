//! `EXISTS (SELECT …)` asks only whether a row comes back, so PostgreSQL
//! 18.6 never computes the subquery's select list, ORDER BY, DISTINCT or
//! GROUP BY keys: `EXISTS (SELECT 1/0 FROM t)` is true over a table with a
//! row, where SPG computed `1/0` and failed. It keeps them where they can
//! change how many rows come back, or whether any does: an aggregate, a
//! set-returning or window function, HAVING, a set operation, OFFSET, or a
//! LIMIT that is not a constant above zero. A WITH query nothing reads is
//! never run either.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, LimitExpr, Literal, SelectItem, SelectStatement, Statement};
use spg_storage::Catalog;

use crate::from_names::Names;

mod ctes;
mod inline_ctes;
mod names;
mod using;
use ctes::drop_unread_ctes;
pub(crate) use names::refuse_missing_names;
pub(crate) use using::refuse_bad_using;

/// Simplify each EXISTS subquery of a SELECT, UPDATE or DELETE.
pub(crate) fn simplify(cat: &Catalog, stmt: &mut Statement) {
    let mut each = |e: &mut Expr| {
        walk(cat, e);
        Ok(())
    };
    let _ = match stmt {
        Statement::Select(s) => {
            inline_ctes::inline_ctes(cat, s);
            drop_unread_ctes(cat, s);
            drop_unread_outputs(cat, s);
            crate::substitute::walk_select_exprs_mut(s, &mut each)
        }
        Statement::Update(u) => crate::substitute::walk_update_exprs_mut(u, &mut each),
        Statement::Delete(d) => crate::substitute::walk_delete_exprs_mut(d, &mut each),
        _ => Ok(()),
    };
}

fn walk(cat: &Catalog, e: &mut Expr) {
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |n| {
            if let Expr::Exists { subquery, .. } = n
                && only_rows_matter(cat, subquery)
            {
                subquery.items = vec![SelectItem::Expr {
                    expr: Expr::Literal(Literal::Integer(1)),
                    alias: None,
                }];
                subquery.order_by.clear();
                subquery.distinct_on.clear();
                subquery.group_by = None;
            }
            Ok(())
        },
        &mut |sub| {
            drop_unread_ctes(cat, sub);
            drop_unread_outputs(cat, sub);
            let _ = crate::substitute::walk_select_exprs_mut(sub, &mut |e| {
                walk(cat, e);
                Ok(())
            });
            Ok(())
        },
    );
}

/// Whether nothing `s` computes beyond its FROM and WHERE changes whether a
/// row comes back.
fn only_rows_matter(cat: &Catalog, s: &SelectStatement) -> bool {
    let limit_ok = match &s.limit {
        None => true,
        Some(LimitExpr::Literal(n)) => *n > 0,
        Some(_) => false,
    };
    if !limit_ok
        || s.offset.is_some()
        || s.having.is_some()
        || !s.unions.is_empty()
        || s.group_by_all
        || s.limit_with_ties
    {
        return false;
    }
    let listed = s.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let ordered = s.order_by.iter().map(|o| &o.expr);
    let keys = (s.group_by.iter().flatten()).chain(&s.distinct_on);
    let dropped: Vec<&Expr> = listed.chain(ordered).chain(keys).collect();
    // what is dropped must still be analysable, as PostgreSQL analyses it
    let Some(scope) = crate::row_stars::from_scope(cat, s, &crate::row_stars::ctes_of(s)) else {
        return false;
    };
    dropped
        .iter()
        .all(|e| !shapes_rows(cat, s, e) && safe(e, &[&scope]))
}

/// Whether `e` aggregates, returns a set or is a window function.
fn shapes_rows(cat: &Catalog, s: &SelectStatement, e: &Expr) -> bool {
    if crate::aggregate::outer_aggregates::has_own_aggregate(e, s, Names::postgres(cat))
        || crate::select::expr_contains_builtin_srf(e)
    {
        return true;
    }
    let mut found = false;
    crate::describe::walk_expr(e, &mut |n| {
        found |= match n {
            Expr::WindowFunction { .. } => true,
            // a user function returning a set
            Expr::FunctionCall { name, .. } => cat.functions_on_path(name).iter().any(|f| {
                f.returns
                    .trim_start()
                    .to_ascii_uppercase()
                    .starts_with("SETOF")
            }),
            _ => false,
        };
    });
    found
}

/// Each output of a FROM subquery of `s` that nothing outside it reads,
/// as NULL: PostgreSQL drops such an output before it plans, so
/// `SELECT count(*) FROM t, LATERAL (SELECT 1/0 AS y) l` counts. Only an
/// output of plain arithmetic is dropped here (no call, no subquery), and
/// any column name `s` mentions anywhere is taken as read.
pub(crate) fn drop_unread_outputs(cat: &Catalog, s: &mut SelectStatement) {
    if s.items
        .iter()
        .any(|i| !matches!(i, SelectItem::Expr { .. }))
    {
        return;
    }
    let mut named: Vec<String> = Vec::new();
    let _ = crate::substitute::walk_select_exprs_mut(s, &mut |e| {
        column_names(e, &mut named);
        Ok(())
    });
    let outer =
        crate::row_stars::from_scope(cat, s, &crate::row_stars::ctes_of(s)).unwrap_or_default();
    let Some(from) = &mut s.from else {
        return;
    };
    // a NATURAL join reads every name both sides share (USING is a condition by now); the
    // walk above reaches the FROM items' subqueries, which may read another's outputs
    if from.joins.iter().any(|j| j.natural) {
        return;
    }
    let joined = from.joins.iter_mut().map(|j| &mut j.table);
    for t in core::iter::once(&mut from.primary).chain(joined) {
        let alias = t.alias.clone();
        // `s (x)` names the outputs anew
        let renamed = t.unnest_column_aliases.clone();
        let Some(q) = t.lateral_subquery.as_deref_mut() else {
            continue;
        };
        // a whole-row reference reads every output
        let whole = alias.as_ref().is_some_and(|a| named.iter().any(|n| n == a));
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
        // each branch's own FROM, then the outer one's other items, name what it may read
        let others: crate::row_stars::Scope = (outer.iter())
            .filter(|(n, _)| alias.as_deref() != Some(n.as_str()))
            .cloned()
            .collect();
        let scopes: Vec<Option<crate::row_stars::Scope>> = branches()
            .map(|b| crate::row_stars::from_scope(cat, b, &crate::row_stars::ctes_of(b)))
            .collect();
        let plain_in_all = |i: usize| {
            branches()
                .zip(&scopes)
                .all(|(b, own)| match (b.items.get(i), own) {
                    (Some(SelectItem::Expr { expr, .. }), Some(own)) => safe(expr, &[own, &others]),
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
                !read && plain_in_all(i)
            })
            .collect();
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

/// Whether computing `e` can raise no error PostgreSQL's analysis would:
/// arithmetic over literals and columns `scope` names, cast to built-in
/// types, nothing called (a missing function, column or type is refused
/// even where nothing computes it).
pub(super) fn safe(e: &Expr, scopes: &[&[(String, Vec<String>)]]) -> bool {
    let mut ok = true;
    crate::describe::walk_expr(e, &mut |n| {
        ok &= match n {
            Expr::Cast { target, .. } => !matches!(target, spg_sql::ast::CastTarget::Named(_)),
            Expr::Literal(_)
            | Expr::Column(_)
            | Expr::Binary { .. }
            | Expr::Unary { .. }
            | Expr::Case { .. }
            | Expr::IsNull { .. } => true,
            _ => false,
        };
    });
    ok && crate::row_stars::resolves(e, scopes)
}
