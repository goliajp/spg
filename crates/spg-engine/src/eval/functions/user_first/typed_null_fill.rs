//! `array_fill` of a NULL whose type the call states: PostgreSQL 18.6
//! answers an array of that type (`array_fill(null::int, array[2])` is
//! integer[] `{NULL,NULL}`), where a value alone has lost it.

use alloc::string::String;

use spg_sql::ast::{CastTarget, Expr, Literal};
use spg_storage::{Row, Value};

use crate::eval::{EvalContext, EvalError};

/// The fill, when the first argument is a typed NULL or a column holding
/// NULL whose type is known; any other call is the dispatch's.
pub(super) fn call(
    name: &str,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Option<Value<'static>>, EvalError> {
    let typed_null = match args.first() {
        Some(Expr::Cast { expr, .. }) => matches!(**expr, Expr::Literal(Literal::Null)),
        Some(Expr::Column(_)) => true,
        _ => false,
    };
    if !name.eq_ignore_ascii_case("array_fill") || args.len() != 2 || !typed_null {
        return Ok(None);
    }
    let Some(array) = crate::describe::describe_expr_type(&args[0], ctx.columns)
        .and_then(crate::user_type_arrays::array_of)
    else {
        return Ok(None);
    };
    if !crate::eval::eval_expr(&args[0], row, ctx)?.is_null() {
        return Ok(None);
    }
    let dims = match crate::eval::eval_expr(&args[1], row, ctx)? {
        Value::IntArray(d) if d.iter().all(|n| n.is_some_and(|n| n >= 0)) => d,
        _ => return Ok(None),
    };
    // the array as its input form reads it, nested a level per dimension
    let mut text = String::from("NULL");
    for n in dims.iter().rev().flatten() {
        let n = usize::try_from(*n).unwrap_or(0);
        text = alloc::format!("{{{}}}", alloc::vec![text; n].join(","));
    }
    if dims.iter().any(|n| *n == Some(0)) {
        text = String::from("{}");
    }
    let cast = Expr::Cast {
        expr: alloc::boxed::Box::new(Expr::Literal(Literal::String(text))),
        target: CastTarget::Named(crate::conversions::pg_type_name_for_error(array)),
    };
    crate::eval::eval_expr(&cast, row, ctx).map(Some)
}
