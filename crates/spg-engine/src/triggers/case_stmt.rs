//! PL/pgSQL's CASE statement.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, Expr, PlPgSqlStmt};
use spg_storage::{Row, Value};

use super::{
    BodyCtx, BodyOutcome, DeferredEmbeddedStmt, TriggerError, eval_with_new_old_and_locals,
    execute_stmts, value_to_literal_expr,
};

/// Run the first branch whose WHEN matches: equals the selector, which is
/// evaluated once, or holds, without one. No match and no ELSE is PG's
/// 20000 `case not found`.
pub(super) fn execute_case(
    selector: Option<&Expr>,
    branches: &[(Vec<Expr>, Vec<PlPgSqlStmt>)],
    else_branch: Option<&[PlPgSqlStmt]>,
    (current_new, old_row, locals, ctx): (
        &mut Option<Row<'static>>,
        Option<&Row<'static>>,
        &mut BTreeMap<String, Value<'static>>,
        &BodyCtx<'_>,
    ),
    deferred: &mut Vec<DeferredEmbeddedStmt>,
) -> Result<BodyOutcome, TriggerError> {
    let eval = |e: &Expr, locals: &BTreeMap<String, Value<'static>>, new: Option<&Row<'static>>| {
        let (cols, table, params) = (ctx.columns, ctx.table_name, ctx.params);
        let (dts, into) = (ctx.default_text_search_config, ctx.select_into_resolver);
        eval_with_new_old_and_locals(e, new, old_row, locals, cols, table, params, dts, into)
            .map_err(|cause| TriggerError::EvalFailed {
                function: ctx.function.into(),
                cause,
            })
    };
    let selector = match selector {
        Some(x) => {
            let v = eval(x, locals, current_new.as_ref())?;
            Some(value_to_literal_expr(&[], 0, v))
        }
        None => None,
    };
    let mut chosen = None;
    'branches: for (whens, body) in branches {
        for w in whens {
            let test = match &selector {
                Some(x) => Expr::Binary {
                    lhs: Box::new(x.clone()),
                    op: BinOp::Eq,
                    rhs: Box::new(w.clone()),
                },
                None => w.clone(),
            };
            if matches!(
                eval(&test, locals, current_new.as_ref())?,
                Value::Bool(true)
            ) {
                chosen = Some(body.as_slice());
                break 'branches;
            }
        }
    }
    let Some(body) = chosen.or(else_branch) else {
        return Err(TriggerError::Sql {
            function: ctx.function.into(),
            sqlstate: Cow::Borrowed("20000"),
            message: "case not found\nHINT:  CASE statement is missing ELSE part.".into(),
        });
    };
    execute_stmts(body, current_new, old_row, locals, ctx, deferred)
}
