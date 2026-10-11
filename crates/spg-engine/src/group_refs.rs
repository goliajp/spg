//! A subquery in a grouped statement reads the outer grouping keys as the
//! group's values. Grouped by `val`, its `lj.val` is that key too, and the
//! group rewrite matches keys by how they are written, so the reference is
//! spelt as the key before it runs. A subquery's own item of the same name
//! needs no exception: unqualified, the name still resolves to it first,
//! and one without the column is refused before the scan.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};

use crate::EngineError;

/// `stmt` with its subqueries' outer key references spelt as the keys, or
/// `None` when there is nothing to change.
pub(crate) fn align_outer_group_refs(
    stmt: &SelectStatement,
    group_exprs: &[Expr],
) -> Option<SelectStatement> {
    let from = stmt.from.as_ref()?;
    let keys: Vec<&str> = group_exprs
        .iter()
        .filter_map(|g| match g {
            Expr::Column(c) if c.qualifier.is_none() => Some(c.name.as_str()),
            _ => None,
        })
        .collect();
    if keys.is_empty() || !has_subquery(stmt) {
        return None;
    }
    let quals: Vec<String> = core::iter::once(&from.primary)
        .chain(from.joins.iter().map(|j| &j.table))
        .map(|t| t.alias.clone().unwrap_or_else(|| t.name.clone()))
        .collect();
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
        let _ = e.for_each_subquery_mut(&mut |sub| {
            align_in(sub, &quals, &keys);
            Ok::<(), EngineError>(())
        });
    }
    Some(out)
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
    let items = stmt.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    items
        .chain(&stmt.having)
        .chain(stmt.order_by.iter().map(|o| &o.expr))
        .any(crate::expr_has_subquery)
}
