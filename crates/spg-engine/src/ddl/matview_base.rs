//! The base table a materialized view is kept up to date from between
//! refreshes.

use alloc::string::String;

use crate::Engine;

impl Engine {
    /// The key of a delta-maintainable view body's base table, the name
    /// its row changes carry: the written name reaches another database's
    /// or another schema's table of that name.
    pub(super) fn matview_base_key(&self, stmt: &spg_sql::ast::SelectStatement) -> Option<String> {
        matview_maintainable_base(stmt).map(|base| self.relation_key(&base))
    }
}

/// v7.39 (round 737, S14/B3 knife 2) — the base table of a DELTA-MAINTAINABLE view body, or None.
/// Strictly narrower than `matview_dep_tables`: ONE stored table, pure projection items, a pure
/// WHERE, and none of the shapes whose delta is not row-local (aggregates / GROUP BY / DISTINCT
/// [ON] / ORDER / LIMIT / OFFSET / windows / SRFs — plus everything the dep collector already bails
/// on). Anything outside refreshes fully, as today.
pub(super) fn matview_maintainable_base(stmt: &spg_sql::ast::SelectStatement) -> Option<String> {
    use spg_sql::ast::SelectItem;
    let deps = super::matview_dep_tables(stmt)?;
    if deps.len() != 1 {
        return None;
    }
    if stmt.distinct
        || !stmt.distinct_on.is_empty()
        || stmt.group_by.is_some()
        || stmt.group_by_all
        || stmt.having.is_some()
        || !stmt.order_by.is_empty()
        || stmt.limit.is_some()
        || stmt.offset.is_some()
        || !stmt.window_check_exprs.is_empty()
        || crate::aggregate::uses_aggregate(stmt)
        || crate::window::select_has_window(stmt)
    {
        return None;
    }
    for item in &stmt.items {
        let SelectItem::Expr { expr, .. } = item else {
            return None;
        };
        if !crate::eval::fully_compilable(expr) || crate::select::expr_contains_builtin_srf(expr) {
            return None;
        }
    }
    if let Some(w) = &stmt.where_
        && !crate::eval::fully_compilable(w)
    {
        return None;
    }
    deps.into_iter().next()
}
