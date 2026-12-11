//! PL/pgSQL's FOR loops over an integer range and over a query's rows.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, PlPgSqlStmt, PlPgSqlStmtKind};
use spg_storage::{Row, Value};

use crate::plpgsql::labels;

use super::{
    BodyCtx, BodyOutcome, DeferredEmbeddedStmt, TriggerError, diagnostics,
    eval_with_new_old_and_locals, execute_stmts, jump_is_mine,
};

/// The walk's state a loop runs its body in.
type At<'a, 'c> = (
    &'a mut Option<Row<'static>>,
    Option<&'a Row<'static>>,
    &'a mut BTreeMap<String, Value<'static>>,
    &'a BodyCtx<'c>,
);

/// Whether an EXIT or CONTINUE jumps: its WHEN is true, or it has none.
pub(super) fn jump_taken(
    ctx: &BodyCtx<'_>,
    (new, old, locals): (
        Option<&Row<'static>>,
        Option<&Row<'static>>,
        &BTreeMap<String, Value<'static>>,
    ),
    when: Option<&Expr>,
) -> Result<bool, TriggerError> {
    let Some(cond) = when else {
        return Ok(true);
    };
    let (cols, table, params) = (ctx.columns, ctx.table_name, ctx.params);
    let (dts, into) = (ctx.default_text_search_config, ctx.select_into_resolver);
    let v = eval_with_new_old_and_locals(cond, new, old, locals, cols, table, params, dts, into)
        .map_err(|c| ctx.failed(c))?;
    Ok(matches!(v, Value::Bool(true)))
}

type Range<'a> = (
    (&'a str, &'a Expr, &'a Expr, bool),
    &'a [PlPgSqlStmt],
    Option<&'a str>,
);

/// `FOR var IN [REVERSE] start..end LOOP`: both bounds inclusive, REVERSE
/// counting down from the first; FOUND says, at the end, whether it ran.
/// Its label qualifies the loop variable.
pub(super) fn for_range(
    loop_: Range<'_>,
    (current_new, old_row, locals, ctx): At<'_, '_>,
    deferred: &mut Vec<DeferredEmbeddedStmt>,
) -> Result<BodyOutcome, TriggerError> {
    let scope = labels::enter(locals, loop_.2, &[loop_.0.0.into()], false);
    let r = range(loop_, (current_new, old_row, &mut *locals, ctx), deferred);
    labels::leave(locals, scope);
    r
}

fn range(
    ((var, start, end, reverse), body, label): Range<'_>,
    (current_new, old_row, locals, ctx): At<'_, '_>,
    deferred: &mut Vec<DeferredEmbeddedStmt>,
) -> Result<BodyOutcome, TriggerError> {
    let bound = |e: &Expr, locals: &BTreeMap<String, Value<'static>>| {
        let (cols, table, params) = (ctx.columns, ctx.table_name, ctx.params);
        let (dts, into) = (ctx.default_text_search_config, ctx.select_into_resolver);
        let new = current_new.as_ref();
        let v =
            eval_with_new_old_and_locals(e, new, old_row, locals, cols, table, params, dts, into)
                .map_err(|c| ctx.failed(c))?;
        match v {
            Value::Int(n) => Ok(i64::from(n)),
            Value::BigInt(n) => Ok(n),
            Value::SmallInt(n) => Ok(i64::from(n)),
            other => Err(TriggerError::UnsupportedConstruct {
                function: ctx.function.into(),
                detail: alloc::format!(
                    "FOR <var> IN start..end: bounds must be integer, got {}",
                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                ),
            }),
        }
    };
    let (lo, hi) = (bound(start, locals)?, bound(end, locals)?);
    let step: i64 = if reverse { -1 } else { 1 };
    let ran = if reverse { lo >= hi } else { lo <= hi };
    let mut i = lo;
    loop {
        crate::stmt_deadline::check(ctx.function)?;
        if if reverse { i < hi } else { i > hi } {
            break;
        }
        // the variable is an integer, whose type a call in the body goes by
        let at = i32::try_from(i).map_or(Value::BigInt(i), Value::Int);
        locals.insert(var.into(), at);
        match execute_stmts(body, current_new, old_row, locals, ctx, deferred)? {
            BodyOutcome::FellThrough => {}
            BodyOutcome::Continue(t) if jump_is_mine(label, t.as_deref()) => {}
            BodyOutcome::Break(t) if jump_is_mine(label, t.as_deref()) => break,
            early => return Ok(early),
        }
        i = i.saturating_add(step);
    }
    diagnostics::set_found(locals, ran);
    Ok(BodyOutcome::FellThrough)
}

/// `FOR target [, …] IN query | EXECUTE text [USING …] LOOP`: the query
/// runs once, and each of its rows binds the target and runs the body.
/// FOUND says, once the loop is done, whether there was a row.
pub(super) fn for_query(
    stmt: &PlPgSqlStmtKind,
    (current_new, old_row, locals, ctx): At<'_, '_>,
    deferred: &mut Vec<DeferredEmbeddedStmt>,
) -> Result<BodyOutcome, TriggerError> {
    let (var, body, label, query, dynamic) = match stmt {
        PlPgSqlStmtKind::ForQuery {
            var,
            query,
            body,
            label,
        } => {
            let mut query = (**query).clone();
            super::substitute_trigger_context_in_statement(
                &mut query,
                current_new.as_ref(),
                old_row,
                locals,
                ctx.columns,
            )
            .map_err(|c| ctx.failed(c))?;
            (var, body, label, query, false)
        }
        PlPgSqlStmtKind::ForExecute {
            var,
            sql_expr,
            using,
            body,
            label,
        } => {
            let at = (current_new.as_ref(), old_row, &*locals);
            let query = super::dynamic::statement(ctx, at, sql_expr, using)?;
            (var, body, label, query, true)
        }
        _ => return Ok(BodyOutcome::FellThrough),
    };
    let rows = {
        let _client = dynamic.then(|| crate::replay_mode::running_client());
        super::into::rows_of(ctx, &query)?
    };
    let scope = labels::enter(locals, label.as_deref(), &[], false);
    let loop_ = (var.as_str(), label.as_deref(), body.as_slice());
    let r = each_row(
        loop_,
        rows,
        (current_new, old_row, &mut *locals, ctx),
        deferred,
    );
    labels::leave(locals, scope);
    r
}

fn each_row(
    (var, label, body): (&str, Option<&str>, &[PlPgSqlStmt]),
    (col_names, rows): (Vec<String>, Vec<Vec<Value<'static>>>),
    (current_new, old_row, locals, ctx): At<'_, '_>,
    deferred: &mut Vec<DeferredEmbeddedStmt>,
) -> Result<BodyOutcome, TriggerError> {
    let any = !rows.is_empty();
    for row in rows {
        super::into::bind_row(ctx, locals, var, &col_names, row)?;
        match execute_stmts(body, current_new, old_row, locals, ctx, deferred)? {
            BodyOutcome::FellThrough => {}
            BodyOutcome::Continue(t) if jump_is_mine(label, t.as_deref()) => {}
            BodyOutcome::Break(t) if jump_is_mine(label, t.as_deref()) => break,
            early => return Ok(early),
        }
    }
    diagnostics::set_found(locals, any);
    Ok(BodyOutcome::FellThrough)
}

/// `WHILE cond LOOP`, until a timeout or a cancel. The condition is read
/// again by the names in force each time round once the path moved, as
/// PostgreSQL 18.6 plans it again then.
pub(super) fn while_loop(
    stmt: &PlPgSqlStmt,
    (current_new, old_row, locals, ctx): At<'_, '_>,
    deferred: &mut Vec<DeferredEmbeddedStmt>,
) -> Result<BodyOutcome, TriggerError> {
    let PlPgSqlStmtKind::While {
        condition,
        body,
        label,
    } = &stmt.kind
    else {
        return Ok(BodyOutcome::FellThrough);
    };
    let mut first = true;
    loop {
        crate::stmt_deadline::check(ctx.function)?;
        let again = if core::mem::take(&mut first) {
            None
        } else {
            super::moved_path::again(ctx.trace, ctx.root, stmt, ctx.function)?
        };
        let condition = match again.as_ref().and_then(|(a, b, _)| a.stmt(b)) {
            Some(PlPgSqlStmt {
                kind: PlPgSqlStmtKind::While { condition, .. },
                ..
            }) => condition,
            _ => condition,
        };
        let (cols, table, params) = (ctx.columns, ctx.table_name, ctx.params);
        let (dts, into) = (ctx.default_text_search_config, ctx.select_into_resolver);
        let v = eval_with_new_old_and_locals(
            condition,
            current_new.as_ref(),
            old_row,
            locals,
            cols,
            table,
            params,
            dts,
            into,
        )
        .map_err(|c| ctx.failed(c))?;
        drop(again);
        if !matches!(v, Value::Bool(true)) {
            return Ok(BodyOutcome::FellThrough);
        }
        // the body shares the walk's state, as an IF branch does
        match execute_stmts(body, current_new, old_row, locals, ctx, deferred)? {
            BodyOutcome::FellThrough => {}
            BodyOutcome::Continue(t) if jump_is_mine(label.as_deref(), t.as_deref()) => {}
            BodyOutcome::Break(t) if jump_is_mine(label.as_deref(), t.as_deref()) => {
                return Ok(BodyOutcome::FellThrough);
            }
            early => return Ok(early),
        }
    }
}
