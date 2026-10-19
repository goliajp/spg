//! `row(name => value, …)`: a record with its fields named, which only a
//! trigger's whole NEW / OLD is built as.

use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{Row, Value};

use super::{EvalContext, EvalError, eval_expr};

/// The record, when every argument is named; `None` otherwise.
pub(super) fn named_row(
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let named: Option<Vec<_>> = (args.iter())
        .map(|a| match a {
            Expr::NamedArg { name, expr } => Some((name.clone(), expr)),
            _ => None,
        })
        .collect();
    let named = named.filter(|n| !n.is_empty())?;
    let fields = (named.into_iter())
        .map(|(n, e)| Ok((n, eval_expr(e, row, ctx)?.into_owned())))
        .collect::<Result<_, EvalError>>();
    Some(fields.map(Value::Composite))
}
