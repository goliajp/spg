//! The calls of a query's subqueries, judged before the scan with the
//! whole rows of the queries around them in scope: `(select nosuch(b))`
//! over `FROM fa b` names `fa` as PostgreSQL 18.6 does, where the row,
//! once substituted, has no type left to name.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{SelectItem, SelectStatement};

use crate::{Engine, EngineError};

/// Each subquery of `stmt`'s list, WHERE and HAVING, and each LATERAL one
/// of its FROM, judged with `rows` reachable.
pub(super) fn check(
    engine: &Engine,
    stmt: &SelectStatement,
    rows: &[(String, String)],
) -> Result<(), EngineError> {
    let mut subs: Vec<&SelectStatement> = Vec::new();
    let items = stmt.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    for e in items.chain(&stmt.where_).chain(&stmt.having) {
        super::collect_subqueries(e, &mut subs);
    }
    if let Some(from) = &stmt.from {
        let refs = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
        subs.extend(
            refs.filter(|t| t.lateral)
                .filter_map(|t| t.lateral_subquery.as_deref()),
        );
    }
    for sub in subs {
        engine.validate_function_names_over(sub, rows)?;
    }
    Ok(())
}
