//! `pg_typeof` of a cast to a pseudo-type, as PostgreSQL 18.6 reports it:
//! `cstring` and `void` report themselves, and a single-value placeholder
//! passes its operand through, so `1::anyelement` is an integer and an
//! untyped `'x'::anyelement` `unknown`. Another pseudo-type is left to the
//! caller: `ROW(1,'x')::r285::record` keeps `r285`.

use spg_sql::ast::Expr;
use spg_storage::{Row, Value};

use super::{EvalContext, EvalError};

pub(super) fn answer(
    name: &str,
    arg: &Expr,
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let named = super::expr_enum_type_name(arg, ctx.columns)?;
    let pseudo = crate::conversions::pseudo_type(named)?;
    let placeholder = matches!(
        pseudo,
        "anyelement" | "anynonarray" | "anycompatible" | "anycompatiblenonarray" | "unknown"
    );
    match arg {
        _ if matches!(pseudo, "cstring" | "void") => Some(Ok(Value::text(pseudo))),
        Expr::Cast { expr, .. } if placeholder && !super::is_unknown_string_literal(expr) => Some(
            super::eval_function_call_inner(name, core::slice::from_ref(&**expr), row, ctx),
        ),
        _ if placeholder => Some(Ok(Value::text("unknown"))),
        _ => None,
    }
}
