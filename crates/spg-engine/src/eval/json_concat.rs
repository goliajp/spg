//! `||` between a json or jsonb value and text.
//!
//! jsonb's own `||` merges two jsonb values, and an untyped literal beside
//! a jsonb is read as one. Typed text beside a jsonb, and anything textual
//! beside a json (which has no `||` of its own), is text concatenation of
//! the value's text output: `'a='::text || '{"a":1}'::jsonb` is
//! `a={"a": 1}`.

use spg_sql::ast::Expr;
use spg_storage::{DataType, Value};

use super::{EvalContext, EvalError};

/// The text `l || r` makes when the pair concatenates as text because of a
/// json or jsonb side; `None` for any other pair. An untyped literal beside
/// a jsonb that is no json is refused as its cast to jsonb would be.
pub(super) fn as_text(
    lhs: &Expr,
    rhs: &Expr,
    l: &Value<'static>,
    r: &Value<'static>,
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let ty = |e: &Expr| crate::describe::describe_expr(e, ctx.columns).map(|s| s.ty);
    let untyped = |e: &Expr| super::is_unknown_string_literal(e);
    for (json, other, v) in [(lhs, rhs, r), (rhs, lhs, l)] {
        if untyped(other) && ty(json) == Some(DataType::Jsonb) {
            let target = spg_sql::ast::CastTarget::Named(alloc::string::String::from("jsonb"));
            if let Err(e) = super::cast::cast_value(v.clone(), target) {
                return Some(Err(e));
            }
        }
    }
    let textual = |e: &Expr| {
        untyped(e)
            || matches!(
                ty(e),
                Some(DataType::Text | DataType::Varchar(_) | DataType::Char(_))
            )
    };
    let joins = |json: &Expr, other: &Expr| match ty(json) {
        Some(DataType::Json) => textual(other),
        Some(DataType::Jsonb) => !untyped(other) && textual(other),
        _ => false,
    };
    if !joins(lhs, rhs) && !joins(rhs, lhs) {
        return None;
    }
    if matches!(l, Value::Null) || matches!(r, Value::Null) {
        return Some(Ok(Value::Null));
    }
    Some(Ok(Value::text(alloc::format!(
        "{}{}",
        super::value_to_text(l),
        super::value_to_text(r)
    ))))
}
