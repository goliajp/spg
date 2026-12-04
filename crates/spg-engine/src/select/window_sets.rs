//! Set-returning items of a window query. PG computes the windows first and
//! expands the sets over each row they were computed for, so a window's
//! value is the same on every row its input row expands to (matches PG18
//! behavior): `SELECT count(*), f(3), row_number() OVER () FROM t` is three
//! rows numbered 1.

use super::*;
use crate::window::rewrite_window_to_columns;

impl Engine {
    /// Whether the window query `stmt` runs its set-returning items after
    /// the windows: an item has one, and no item is an aggregate, which the
    /// windows are over.
    pub(super) fn sets_after_windows(&self, stmt: &SelectStatement) -> bool {
        let item_set = |i: &SelectItem| matches!(i, SelectItem::Expr { expr, .. } if self.expr_contains_srf(expr));
        stmt.items.iter().any(item_set)
            && stmt.group_by.is_none()
            && !crate::aggregate::uses_aggregate(stmt)
    }

    /// Run `stmt`'s projection, ORDER BY, DISTINCT and LIMIT over its input
    /// rows each with its window values appended as `__win_N` (`ext_cols`),
    /// `items` the target list reading them.
    #[allow(clippy::too_many_arguments)] // the window pipeline's state at hand-off
    pub(super) fn window_sets(
        &self,
        stmt: &SelectStatement,
        items: Vec<SelectItem>,
        window_nodes: &[Expr],
        (filtered, win_vals): (&[&Row<'static>], &[Vec<Value<'static>>]),
        ext_cols: Vec<ColumnSchema>,
        alias: &str,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let rows = (filtered.iter().enumerate())
            .map(|(i, r)| {
                let mut v = r.values.clone();
                v.extend(win_vals.iter().map(|w| w[i].clone()));
                Row::new(v)
            })
            .collect();
        let mut over = stmt.clone();
        over.items = Vec::with_capacity(items.len());
        for item in items {
            if matches!(item, SelectItem::Expr { .. }) {
                over.items.push(item);
                continue;
            }
            // a wildcard is the input's columns, not the window values after them
            let (mysql, cat) = (self.sess().speaks_mysql, Some(self.active_catalog()));
            let hidden = window_nodes.len();
            let cols = build_projection_hiding_tail(&[item], &ext_cols, alias, mysql, hidden, cat)?;
            over.items
                .extend(cols.into_iter().map(|p| SelectItem::Expr {
                    expr: p.expr,
                    alias: Some(p.output_name),
                }));
        }
        over.where_ = None;
        for o in &mut over.order_by {
            rewrite_window_to_columns(&mut o.expr, window_nodes);
        }
        self.exec_select_over_rows(&over, rows, ext_cols, alias, cancel)
    }
}
