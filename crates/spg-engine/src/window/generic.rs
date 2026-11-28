//! An aggregate over each row's window frame through the aggregate module's
//! own state, for every aggregate the running fast path does not model.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, WindowFrame};
use spg_storage::{Row, Value};

use super::{
    FrameExclusion, effective_frame, frame_bounds_for_row, frame_exclusion, frame_row_excluded,
    peer_group_end, peer_group_start,
};
use crate::EngineError;
use crate::describe::describe_expr;
use crate::eval::{self, EvalContext};

/// The user aggregate a window call of `name(args)` calls where a built-in
/// has the name too, as a GROUP BY's call of it resolves.
pub(super) fn user_pick<'c>(
    name: &str,
    args: &[Expr],
    ctx: &EvalContext<'c>,
) -> Option<&'c spg_storage::AggregateDef> {
    let cat = ctx.catalog?;
    let path = ctx.engine.and_then(|e| e.session_param("search_path"));
    let ahead = crate::eval::functions::user_first::ahead_of_catalog(path);
    let builtin = crate::aggregate::is_builtin_aggregate_name(name);
    crate::aggregate::user_first::pick(cat, name, args, ctx.columns, builtin, &ahead)
}

/// An aggregate over each row's window frame (bounds, EXCLUDE, FILTER), through
/// the aggregate module's own state, so it answers as it would in a GROUP BY.
#[allow(clippy::too_many_arguments)]
pub(super) fn generic_aggregate_window(
    name: &str,
    args: &[Expr],
    ordered: bool,
    frame: Option<&WindowFrame>,
    filter_pass: &[bool],
    slice: &[(Vec<Value<'static>>, Vec<(Value, bool, Option<bool>)>, usize)],
    filtered_rows: &[&Row<'static>],
    ctx: &EvalContext<'_>,
    out_vals: &mut [Value],
) -> Result<(), EngineError> {
    // Pre-evaluate the argument(s) once per row: the frame walk below
    // revisits the same rows for every output row.
    let eval_arg = |n: usize| -> Result<Vec<Value<'static>>, EngineError> {
        slice
            .iter()
            .map(|(_, _, idx)| eval::eval_expr(&args[n], filtered_rows[*idx], ctx))
            .collect::<Result<_, _>>()
            .map_err(EngineError::Eval)
    };
    let arg1 = if args.is_empty() {
        Vec::new()
    } else {
        eval_arg(0)?
    };
    let arg2 = if args.len() > 1 {
        Some(eval_arg(1)?)
    } else {
        None
    };
    let name = crate::aggregate::canonical_agg_name(name);
    let picked = user_pick(name, args, ctx);
    let kind = match picked {
        Some(_) => crate::aggregate::AggKind::User,
        None => crate::aggregate::classify_agg_name(name),
    };
    // a user aggregate folds each frame's argument tuples
    let user = match (kind, ctx.catalog) {
        (crate::aggregate::AggKind::User, Some(cat)) => {
            let cols = (0..args.len())
                .map(eval_arg)
                .collect::<Result<Vec<_>, _>>()?;
            let agg = match picked {
                Some(def) => crate::aggregate::user::of(cat, def)?,
                None => crate::aggregate::user::resolve(cat, name, args.len())?,
            };
            if let Some(detail) = ctx
                .engine
                .and_then(|e| e.aggregate_call_denied(&agg.def.key(), "function"))
            {
                return Err(crate::EvalError::TypeMismatch { detail }.into());
            }
            Some((agg, cols))
        }
        _ => None,
    };
    let eff = effective_frame(frame, ordered)?;
    let exclude = frame_exclusion(frame)?;
    for i in 0..slice.len() {
        let (lo, hi) = frame_bounds_for_row(&eff, i, slice)?;
        let (peer_start, peer_end) =
            if matches!(exclude, FrameExclusion::Group | FrameExclusion::Ties) {
                (peer_group_start(slice, i), peer_group_end(slice, i))
            } else {
                (0, 0)
            };
        if let Some((agg, cols)) = &user {
            let rows: Vec<Vec<Value<'static>>> = (lo..=hi)
                .filter(|&j| lo <= hi && !frame_row_excluded(exclude, j, i, peer_start, peer_end))
                .filter(|&j| filter_pass[j])
                .map(|j| cols.iter().map(|c| c[j].clone()).collect())
                .collect();
            let v = crate::aggregate::user::fold(agg, rows.iter().map(Vec::as_slice), ctx)?;
            out_vals[slice[i].2] = v;
            continue;
        }
        let mut st = crate::aggregate::AggState::default();
        if lo <= hi {
            for j in lo..=hi {
                if frame_row_excluded(exclude, j, i, peer_start, peer_end) || !filter_pass[j] {
                    continue;
                }
                let v = arg1.get(j).unwrap_or(&Value::Null);
                crate::aggregate::update_state(
                    &mut st,
                    kind,
                    name,
                    v,
                    arg2.as_ref().and_then(|a| a.get(j)),
                    None,
                    // Window aggregates do not resolve the argument's
                    // enum labels or collation yet — same gap, one place.
                    None,
                    None,
                    ctx.mysql_dialect,
                )
                .map_err(EngineError::Eval)?;
            }
        }
        let (_, _, idx) = &slice[i];
        let v =
            crate::aggregate::finalize(name, &st, ctx.mysql_dialect).map_err(EngineError::Eval)?;
        let ty = args
            .first()
            .and_then(|a| describe_expr(a, ctx.columns))
            .map(|s| s.ty);
        let stacks = ty
            .and_then(crate::conversions::array_element_type)
            .is_some();
        crate::array_stack::null_refused(name, stacks, &st.items).map_err(EngineError::Eval)?;
        // a timestamptz rides as a timestamp; the argument's type says so
        let v = match (v, ty) {
            (Value::TimestampArray(items), Some(spg_storage::DataType::Timestamptz)) => {
                Value::TimestamptzArray(items)
            }
            (v, _) => v,
        };
        out_vals[*idx] = v;
    }
    Ok(())
}
