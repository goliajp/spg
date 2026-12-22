//! The subqueries of a statement, checked as their own statements in a
//! scope that also reaches the outer relations by name: `a.s` inside
//! `(SELECT … FROM zb b WHERE b.g = a.s + 1)` is the outer column, typed
//! as PostgreSQL types it before any row. Only a qualified outer reference
//! is added under its alias, none under an alias the subquery declares
//! itself, and every outer column after the subquery's own, so a name
//! never resolves outward where the subquery's own would answer.

use alloc::format;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};
use spg_storage::{Catalog, ColumnSchema};

use super::level::Level;
use crate::EngineError;

/// The aliases a statement's FROM names, each with its relation's columns.
fn relations<'c>(
    stmt: &SelectStatement,
    cat: &'c Catalog,
) -> Vec<(&'c [ColumnSchema], alloc::string::String)> {
    let Some(from) = &stmt.from else {
        return Vec::new();
    };
    (core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)))
        .filter_map(|t| {
            let rel = cat.get_written(&t.name, t.qualified)?;
            let alias = t
                .alias
                .clone()
                .unwrap_or_else(|| spg_sql::namespace::bare_of(&t.name).into());
            Some((rel.schema().columns.as_slice(), alias))
        })
        .collect()
}

pub(super) fn check(
    stmt: &SelectStatement,
    cat: &Catalog,
    mysql: bool,
    level: Option<&Level<'_>>,
) -> Result<(), EngineError> {
    let outer = relations(stmt, cat);
    if outer.is_empty() {
        return Ok(());
    }
    let items = stmt.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let mut first = Ok(());
    for e in items.chain(&stmt.where_).chain(&stmt.having) {
        crate::describe::walk_expr(e, &mut |n| {
            let sub = match n {
                Expr::ScalarSubquery(s) | Expr::Exists { subquery: s, .. } => s,
                Expr::InSubquery { subquery, .. } => subquery,
                _ => return,
            };
            if first.is_ok() {
                first = in_scope(sub, &outer, cat, mysql, level);
            }
        });
        first.clone()?;
    }
    Ok(())
}

fn in_scope(
    sub: &SelectStatement,
    outer: &[(&[ColumnSchema], alloc::string::String)],
    cat: &Catalog,
    mysql: bool,
    level: Option<&Level<'_>>,
) -> Result<(), EngineError> {
    let inner = relations(sub, cat);
    // the subquery's own columns first, as its FROM lays them out; then the
    // outer ones by alias, and bare, so an unquoted name the subquery does
    // not have finds the outer column before any case-folded match
    let mut cols: Vec<ColumnSchema> = crate::select::from_columns(cat, sub).to_vec();
    for (rel, alias) in (outer.iter()).filter(|(_, a)| inner.iter().all(|(_, b)| b != a)) {
        for c in rel.iter() {
            let mut q = c.clone();
            q.name = format!("{alias}.{}", c.name);
            cols.push(q);
        }
    }
    cols.extend(outer.iter().flat_map(|(rel, _)| rel.iter().cloned()));
    match level {
        Some(outer) => Level {
            engine: outer.engine,
            stmt: sub,
            outer: Some(outer),
        }
        .check(&cols, cat, mysql),
        None => super::check(sub, &cols, cat, mysql),
    }
}
