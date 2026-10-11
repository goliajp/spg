//! A grouped statement matches its grouping keys by how they are written,
//! so `lj.val` beside `GROUP BY val` is spelt as the key before the check
//! and the rewrite run. A subquery reads the outer keys as the group's
//! values. Grouped by `val`, its `lj.val` is that key too, and the
//! group rewrite matches keys by how they are written, so the reference is
//! spelt as the key before it runs. A subquery's own item of the same name
//! needs no exception: unqualified, the name still resolves to it first,
//! and one without the column is refused before the scan.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};

use crate::EngineError;

/// `stmt` and its grouping keys with every reference spelt as a key is, or
/// `None` for the statement when nothing changed. A single table's own
/// qualifier is dropped from its columns first, as `lj.val` and `val` name
/// the same column there; the subqueries' outer references follow.
pub(crate) fn align(
    stmt: &SelectStatement,
    mut group_exprs: Vec<Expr>,
) -> (Option<SelectStatement>, Vec<Expr>) {
    let Some(from) = stmt.from.as_ref() else {
        return (None, group_exprs);
    };
    let quals: Vec<String> = core::iter::once(&from.primary)
        .chain(from.joins.iter().map(|j| &j.table))
        .map(|t| t.alias.clone().unwrap_or_else(|| t.name.clone()))
        .collect();
    // over a join the qualifier is what tells two `id`s apart
    let own = from.joins.is_empty().then(|| quals[0].as_str());
    let names_own = |e: &Expr| {
        let mut hit = false;
        let on_col = &mut |c: &spg_sql::ast::ColumnName| {
            hit |= own.is_some() && c.qualifier.as_deref() == own
        };
        crate::expr_analysis::visit_expr_columns_and_subqueries(e, on_col, &mut |_| {});
        hit
    };
    if !has_subquery(stmt) && !top_exprs(stmt).chain(&group_exprs).any(names_own) {
        return (None, group_exprs);
    }
    let strip = |n: &mut Expr| {
        if let Expr::Column(c) = n
            && own.is_some()
            && c.qualifier.as_deref() == own
        {
            c.qualifier = None;
        }
    };
    for g in &mut group_exprs {
        let _ = g.for_each_node_mut(
            &mut |n| {
                strip(n);
                Ok::<(), EngineError>(())
            },
            &mut |_| Ok(()),
        );
    }
    let keys: Vec<String> = group_exprs
        .iter()
        .filter_map(|g| match g {
            Expr::Column(c) if c.qualifier.is_none() => Some(c.name.clone()),
            _ => None,
        })
        .collect();
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    let mut out = stmt.clone();
    let mut slots: Vec<&mut Expr> = out
        .items
        .iter_mut()
        .filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        })
        .collect();
    slots.extend(out.having.as_mut());
    slots.extend(out.order_by.iter_mut().map(|o| &mut o.expr));
    for e in slots {
        let _ = e.for_each_node_mut(
            &mut |n| {
                strip(n);
                Ok::<(), EngineError>(())
            },
            &mut |sub| {
                if !keys.is_empty() {
                    align_in(sub, &quals, &keys);
                }
                Ok(())
            },
        );
    }
    (Some(out), group_exprs)
}

fn align_in(sub: &mut SelectStatement, quals: &[String], keys: &[&str]) {
    let _ = crate::substitute::walk_select_exprs_mut(sub, &mut |e| {
        e.for_each_node_mut(
            &mut |n| {
                if let Expr::Column(c) = n
                    && c.qualifier.as_ref().is_some_and(|q| quals.contains(q))
                    && keys.contains(&c.name.as_str())
                {
                    c.qualifier = None;
                }
                Ok(())
            },
            &mut |inner| {
                align_in(inner, quals, keys);
                Ok(())
            },
        )
    });
}

fn has_subquery(stmt: &SelectStatement) -> bool {
    top_exprs(stmt).any(crate::expr_has_subquery)
}

/// The select list, HAVING and ORDER BY: where a grouped statement reads.
fn top_exprs(stmt: &SelectStatement) -> impl Iterator<Item = &Expr> {
    let items = stmt.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    items
        .chain(&stmt.having)
        .chain(stmt.order_by.iter().map(|o| &o.expr))
}
