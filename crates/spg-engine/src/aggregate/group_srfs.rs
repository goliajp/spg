//! Set-returning items of an aggregate query's target list. PG runs them
//! after aggregation, over each group's output row, the plain projection's
//! way: several expand in lockstep, the shorter padded with NULL. A user
//! `RETURNS SETOF` function counts as a built-in one does.

use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, Literal, OrderBy, SrcToken};
use spg_storage::{ColumnSchema, Row, Value};

use crate::eval::{EvalContext, EvalError};
use crate::plpgsql::errors::engine_to_eval;
use crate::select::srf_plan::{SrfPlan, build_srf_plan, expand_srf_row_with};

/// The qualifier of a sort key pinned to an output column by position, its
/// name the position: a key the statement wrote names no such relation, as
/// the checks before the scan have refused one that does, so an alias
/// written `__out_0` is still read by its name.
const OUT_COLUMN: &str = "__out_";

pub(super) struct GroupSrfs<'e> {
    engine: &'e crate::Engine,
    /// The positions of the set-returning items.
    idxs: Vec<usize>,
    /// The items, every position but those a NULL the expansion leaves alone.
    targets: Vec<Expr>,
    plan: SrfPlan,
}

impl<'e> GroupSrfs<'e> {
    /// `None` where no item (rewritten over the group's synthetic columns,
    /// so `unnest(array_agg(x))` is seen as the SRF it is) returns a set.
    pub(super) fn of(
        items: &[Option<Expr>],
        engine: Option<&'e crate::Engine>,
        ctx: &EvalContext<'_>,
    ) -> Result<Option<Self>, EvalError> {
        let Some(engine) = engine else {
            return Ok(None);
        };
        let set = |r: &Option<Expr>| r.as_ref().is_some_and(|e| engine.expr_contains_srf(e));
        let idxs: Vec<usize> = (0..items.len()).filter(|&i| set(&items[i])).collect();
        if idxs.is_empty() {
            return Ok(None);
        }
        let targets: Vec<Expr> = items
            .iter()
            .map(|r| match r {
                Some(e) if set(r) => e.clone(),
                _ => Expr::Literal(Literal::Null),
            })
            .collect();
        let plan = build_srf_plan(engine, &targets, &idxs, ctx).map_err(engine_to_eval)?;
        Ok(Some(Self {
            engine,
            idxs,
            targets,
            plan,
        }))
    }

    pub(super) fn is_set(&self, i: usize) -> bool {
        self.idxs.contains(&i)
    }

    /// A key that is a set-returning item sorts by that output column, one
    /// value per expanded row: the item's expression (`ORDER BY 3` or its
    /// alias, put in place before any catalog could tell it a set), or a
    /// position a built-in set keeps. The column is named by its position,
    /// as two outputs may share a name (`f(2), f(3) ORDER BY 3`).
    pub(super) fn pin_order_keys(&self, order_by: &[OrderBy], keys: &mut [Expr]) {
        for (key, written) in keys.iter_mut().zip(order_by) {
            let at = match key {
                // `3 COLLATE "C"` is a constant, not a position
                Expr::Literal(Literal::Integer(n)) if written.collation.is_none() => {
                    (usize::try_from(*n).ok().and_then(|n| n.checked_sub(1)))
                        .filter(|i| self.idxs.contains(i))
                }
                _ => self.idxs.iter().copied().find(|&i| self.targets[i] == *key),
            };
            if let Some(i) = at {
                *key = Expr::Column(ColumnName {
                    token: SrcToken::NONE,
                    qualifier: Some(alloc::string::String::from(OUT_COLUMN)),
                    name: alloc::format!("{i}"),
                });
            }
        }
    }

    /// The rows one group's output row `values` expands to.
    pub(super) fn expand(
        &mut self,
        values: &[Value<'static>],
        srow: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<Vec<Row<'static>>, EvalError> {
        let expanded = expand_srf_row_with(self.engine, &mut self.plan, &self.targets, srow, ctx)
            .map_err(engine_to_eval)?;
        Ok(expanded
            .into_iter()
            .map(|row| {
                let mut vals = values.to_vec();
                for &i in &self.idxs {
                    if let (Some(slot), Some(v)) = (vals.get_mut(i), row.values.get(i)) {
                        *slot = v.clone();
                    }
                }
                Row::new(vals)
            })
            .collect())
    }
}

/// Per sort key, the output column it reads: one pinned by position, or a
/// name (an alias over a set-returning item) nothing in the synthetic
/// schema has, which carries `__agg_N` / `__grp_K` and no aliases; the
/// expansion put one value per row there. Synthetic names keep precedence.
pub(super) fn out_key_positions(
    keys: &[Expr],
    synth_ctx: &EvalContext<'_>,
    out_columns: &[ColumnSchema],
) -> Vec<Option<usize>> {
    keys.iter()
        .map(|e| {
            let Expr::Column(c) = e else {
                return None;
            };
            if c.qualifier.as_deref() == Some(OUT_COLUMN) {
                return c.name.parse().ok();
            }
            if c.qualifier.is_some() || crate::eval::find_column_pos(c, synth_ctx).is_some() {
                return None;
            }
            (out_columns.iter()).position(|oc| oc.name.eq_ignore_ascii_case(&c.name))
        })
        .collect()
}
