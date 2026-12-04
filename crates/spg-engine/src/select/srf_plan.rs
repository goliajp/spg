//! Set-returning calls in a target list: lifted out of their items, run once
//! per input row, and zipped in lockstep, a shorter set padded with NULL.

use super::*;

/// What a target-list position evaluates: a projected item, or a bare
/// expression where no output column is being described (an aggregated
/// group's items).
pub(crate) trait TargetItem {
    fn target_expr(&self) -> &Expr;
}

impl TargetItem for ProjectedItem {
    fn target_expr(&self) -> &Expr {
        &self.expr
    }
}

impl TargetItem for Expr {
    fn target_expr(&self) -> &Expr {
        self
    }
}

/// Everything about a target-list SRF that does not depend on the row. An
/// SRF may sit anywhere inside an item (`upper(unnest(a))`, `unnest(a) + 10`):
/// each SRF node is lifted into a synthetic column (`__srf_k`) by value, the
/// item rewritten to read it, and evaluated once per output row. Built once,
/// not per input row.
pub(crate) struct SrfPlan {
    /// The lifted SRF calls, in slot order.
    pub(super) nodes: alloc::vec::Vec<spg_sql::ast::Expr>,
    /// Per slot, whether the call reaches an overload that returns one
    /// value (`f(int) RETURNS int` beside `f(text) RETURNS SETOF int`),
    /// decided once from the input's column types.
    scalar: alloc::vec::Vec<bool>,
    /// Per projection position, the expression with its SRF calls replaced
    /// by `__srf_N` column references. `None` means the item has none.
    pub(super) rewritten: alloc::vec::Vec<Option<spg_sql::ast::Expr>>,
    /// The input schema followed by one column per slot. Only the slots'
    /// TYPES vary per row, and they are patched in place.
    ext_cols: alloc::vec::Vec<ColumnSchema>,
    /// v7.39 (round 743) — the rewritten projection COMPILED against the
    /// extended schema, once per plan. The per-output-row evaluation ran
    /// the interpreter (~560 ns/row on the unnest panel cell); the Step
    /// VM reads the `__srf_N` slots as plain columns. `None` = that item
    /// is not fully compilable and keeps the interpreter.
    compiled: alloc::vec::Vec<Option<eval::CompiledExpr>>,
    base_cols: usize,
}

pub(crate) fn build_srf_plan(
    engine: &Engine,
    projection: &[impl TargetItem],
    srf_idxs: &[usize],
    ctx: &EvalContext<'_>,
) -> Result<SrfPlan, EngineError> {
    // Lift every SRF node out of every item that contains one.
    let mut nodes: Vec<spg_sql::ast::Expr> = Vec::new();
    let mut rewritten: Vec<Option<spg_sql::ast::Expr>> = alloc::vec![None; projection.len()];
    let mut reject: Option<EngineError> = None;
    for &i in srf_idxs {
        let mut e = projection[i].target_expr().clone();
        crate::expr_analysis::rewrite_nodes_mut(&mut e, &mut |n| {
            if reject.is_some() {
                return true;
            }
            // PG refuses a set-returning function inside a conditional: the set
            // would have to be produced before anyone knows whether the branch
            // is even taken.
            let conditional = match n {
                spg_sql::ast::Expr::Case { .. } => Some("CASE"),
                spg_sql::ast::Expr::FunctionCall { name, .. }
                    if name.eq_ignore_ascii_case("coalesce") =>
                {
                    Some("COALESCE")
                }
                _ => None,
            };
            if let Some(kind) = conditional
                && engine.set_call_in(n, ctx.columns).is_some()
            {
                reject = Some(EngineError::Unsupported(alloc::format!(
                    "set-returning functions are not allowed in {kind}"
                )));
                return true;
            }
            if !engine.is_srf_node(n) {
                return false;
            }
            let slot = nodes.len();
            nodes.push(n.clone());
            *n = spg_sql::ast::Expr::Column(spg_sql::ast::ColumnName {
                token: spg_sql::ast::SrcToken::NONE,
                qualifier: None,
                name: alloc::format!("__srf_{slot}"),
            });
            true
        });
        rewritten[i] = Some(e);
    }
    if let Some(err) = reject {
        return Err(err);
    }
    let base_cols = ctx.columns.len();
    let mut ext_cols: Vec<ColumnSchema> = ctx.columns.to_vec();
    for (slot, node) in nodes.iter().enumerate() {
        // a timestamptz slot is typed before compiling: its values are timestamps
        let tz = crate::describe::series::srf_call_type(node, ctx.columns, ctx.catalog)
            == Some(DataType::Timestamptz);
        let ty = if tz {
            DataType::Timestamptz
        } else {
            DataType::Text
        };
        let mut col = ColumnSchema::new(alloc::format!("__srf_{slot}"), ty, true);
        crate::user_type_arrays::unnested(node, ctx.columns, ctx.catalog, &mut col);
        ext_cols.push(col);
    }
    // v7.39 (round 743) — compile the rewritten items against the
    // EXTENDED schema. The slot columns' declared type is a per-row
    // patched detail the compiled column read does not consult.
    let compiled: Vec<Option<eval::CompiledExpr>> = {
        let mut ext_ctx = ctx.clone();
        ext_ctx.columns = &ext_cols;
        projection
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let e = rewritten[i].as_ref().unwrap_or(p.target_expr());
                if eval::fully_compilable(e) {
                    Some(eval::compile_expr(e, &ext_ctx))
                } else {
                    None
                }
            })
            .collect()
    };
    let scalar = (nodes.iter())
        .map(|n| engine.srf_node_in(n, ctx.columns) == Some(false))
        .collect();
    Ok(SrfPlan {
        nodes,
        scalar,
        rewritten,
        ext_cols,
        compiled,
        base_cols,
    })
}

/// One input row expanded through a plan built once for the whole scan.
pub(crate) fn expand_srf_row_with(
    engine: &Engine,
    plan: &mut SrfPlan,
    projection: &[impl TargetItem],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Vec<Row<'static>>, EngineError> {
    let mut lists: Vec<Vec<Value<'static>>> = Vec::with_capacity(plan.nodes.len());
    for (n, &scalar) in plan.nodes.iter().zip(&plan.scalar) {
        lists.push(if scalar {
            alloc::vec![eval::eval_expr(n, row, ctx).map_err(EngineError::Eval)?]
        } else {
            engine.set_values(n, row, ctx)?
        });
    }
    let n_rows = lists.iter().map(Vec::len).max().unwrap_or(0);
    // Only the slots' element types depend on the row; the names and the
    // input schema around them do not.
    for (slot, list) in lists.iter().enumerate() {
        // the call's type where it is known: a value does not tell a
        // timestamptz from a timestamp, a varchar from a text, an oid from a
        // bigint, and a NULL tells nothing
        let declared = crate::describe::series::srf_call_type(
            &plan.nodes[slot],
            &plan.ext_cols[..plan.base_cols],
            ctx.catalog,
        );
        plan.ext_cols[plan.base_cols + slot].ty = declared
            .or_else(|| list.iter().find_map(|v| v.data_type()))
            .unwrap_or(DataType::Text);
    }
    let mut ext_ctx = ctx.clone();
    ext_ctx.columns = &plan.ext_cols;
    let mut out = Vec::with_capacity(n_rows);
    // v7.39 (round 726) — the base columns are the SAME for every
    // expanded row; clone them once and rewrite only the SRF slots per
    // k. The old form cloned the whole input row per OUTPUT row — for
    // `unnest(ARRAY[id, g])` over d that was a 100k-fold clone of a
    // TEXT column the projection never reads.
    let base_len = row.values.len();
    let mut ext_vals = row.values.clone();
    ext_vals.resize(base_len + lists.len(), Value::Null);
    let mut eval_stack: alloc::vec::Vec<Value<'static>> = alloc::vec::Vec::new();
    for k in 0..n_rows {
        for (slot, list) in lists.iter().enumerate() {
            // Past the end of THIS srf's rows → NULL (PG pads).
            ext_vals[base_len + slot] = list.get(k).cloned().unwrap_or(Value::Null);
        }
        let ext_row = Row::new(core::mem::take(&mut ext_vals));
        let mut vals = Vec::with_capacity(projection.len());
        for (i, p) in projection.iter().enumerate() {
            // v7.39 (round 743) — compiled when possible; the
            // interpreter for the rest, with its exact wording.
            vals.push(match &plan.compiled[i] {
                Some(c) => eval::eval_compiled(c, &ext_row, &ext_ctx, &mut eval_stack)
                    .map_err(EngineError::Eval)?,
                None => {
                    let expr = plan.rewritten[i].as_ref().unwrap_or(p.target_expr());
                    eval::eval_expr(expr, &ext_row, &ext_ctx).map_err(EngineError::Eval)?
                }
            });
        }
        ext_vals = ext_row.values;
        out.push(Row::new(vals));
    }
    Ok(out)
}

/// One input row through a plan built for it alone.
pub(super) fn expand_srf_row(
    engine: &Engine,
    projection: &[impl TargetItem],
    srf_idxs: &[usize],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Vec<Row<'static>>, EngineError> {
    let mut plan = build_srf_plan(engine, projection, srf_idxs, ctx)?;
    expand_srf_row_with(engine, &mut plan, projection, row, ctx)
}
