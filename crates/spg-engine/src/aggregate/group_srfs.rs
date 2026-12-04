//! Set-returning items of an aggregate query's target list. PG runs them
//! after aggregation, over each group's output row, the plain projection's
//! way: several expand in lockstep, the shorter padded with NULL. A user
//! `RETURNS SETOF` function counts as a built-in one does.

use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, Literal, SrcToken};
use spg_storage::{ColumnSchema, Row, Value};

use crate::eval::{EvalContext, EvalError};
use crate::plpgsql::errors::engine_to_eval;
use crate::select::srf_plan::{SrfPlan, build_srf_plan, expand_srf_row_with};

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

    /// A key that is a set-returning item (`ORDER BY 2`, or its alias, put
    /// in place before any catalog could tell it a set) sorts by the output
    /// column, one value per expanded row.
    pub(super) fn name_order_keys(&self, columns: &[ColumnSchema], keys: &mut [Expr]) {
        for key in keys {
            if let Some(&i) = self.idxs.iter().find(|&&i| self.targets[i] == *key) {
                *key = Expr::Column(ColumnName {
                    token: SrcToken::NONE,
                    qualifier: None,
                    name: columns[i].name.clone(),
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
