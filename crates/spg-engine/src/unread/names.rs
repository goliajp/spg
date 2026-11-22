//! What PostgreSQL 18.6's analysis refuses in a FROM subquery's output
//! though nothing reads it: a name no FROM item in reach has.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};
use spg_storage::Catalog;

/// A top-level SELECT's FROM subqueries refuse a name no FROM item in reach
/// has, as PostgreSQL's analysis does, though nothing reads that output and
/// the executor would never compute it (`(SELECT a, nosuch b FROM mt) s`).
/// Only where every scope in reach is known.
pub(crate) fn refuse_missing_names(
    cat: &Catalog,
    s: &SelectStatement,
) -> Result<(), crate::EngineError> {
    let Some(outer) = crate::row_stars::from_scope(cat, s, &crate::row_stars::ctes_of(s)) else {
        return Ok(());
    };
    let Some(from) = &s.from else {
        return Ok(());
    };
    let joined = from.joins.iter().map(|j| &j.table);
    for t in core::iter::once(&from.primary).chain(joined) {
        let Some(q) = t.lateral_subquery.as_deref() else {
            continue;
        };
        let others: crate::row_stars::Scope = (outer.iter())
            .filter(|(n, _)| t.alias.as_deref() != Some(n.as_str()))
            .cloned()
            .collect();
        let Some(own) = crate::row_stars::from_scope(cat, q, &crate::row_stars::ctes_of(q)) else {
            continue;
        };
        for item in &q.items {
            if let SelectItem::Expr { expr, .. } = item {
                missing_column(expr, &[&own, &others])?;
            }
        }
    }
    Ok(())
}

/// PostgreSQL's refusal of a column `e` names that no FROM item in
/// `scopes` has, nearest first: `column "nosuch" does not exist`, or
/// `column mt.nosuch does not exist` of a relation that is there.
fn missing_column(e: &Expr, scopes: &[&[(String, Vec<String>)]]) -> Result<(), crate::EngineError> {
    let mut err = None;
    // a subquery's names are its own FROM's
    let mut e = e.clone();
    let _ = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |n| {
            let Expr::Column(c) = n else {
                return Ok(());
            };
            // a table's system columns are in no scope's list
            if crate::select::SYSTEM_COLUMNS
                .iter()
                .any(|k| k.eq_ignore_ascii_case(&c.name))
            {
                return Ok(());
            }
            let items = || scopes.iter().flat_map(|s| s.iter());
            let has = |cols: &Vec<String>| cols.iter().any(|k| k.eq_ignore_ascii_case(&c.name));
            let message = match &c.qualifier {
                Some(q) => items()
                    .find(|(n, _)| n.eq_ignore_ascii_case(q))
                    .filter(|(_, cols)| !has(cols))
                    .map(|_| alloc::format!("column {q}.{} does not exist", c.name)),
                None => (!items().any(|(n, cols)| has(cols) || n.eq_ignore_ascii_case(&c.name)))
                    .then(|| alloc::format!("column \"{}\" does not exist", c.name)),
            };
            if err.is_none() {
                err = message;
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    err.map_or(Ok(()), |m| Err(crate::EngineError::Unsupported(m)))
}
