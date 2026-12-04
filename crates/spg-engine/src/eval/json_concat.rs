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
    // only a json value can make this pair text; ask no types otherwise
    if !matches!(l, Value::Json(_)) && !matches!(r, Value::Json(_)) {
        return None;
    }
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

/// An untyped literal beside an array, a tsvector, a bytea or a bit string
/// is read as the other side's type, as PG resolves the `||` that type has
/// (`anycompatiblearray || anycompatiblearray`, `tsvector || tsvector`,
/// `bytea || bytea`, `varbit || varbit`); any other pair comes back as it
/// went in.
pub(super) fn literal_as_typed_side(
    lhs: &Expr,
    rhs: &Expr,
    l: Value<'static>,
    r: Value<'static>,
    ctx: &EvalContext<'_>,
) -> Result<(Value<'static>, Value<'static>), EvalError> {
    let untyped = |e: &Expr| super::is_unknown_string_literal(e);
    if !untyped(lhs) && !untyped(rhs) {
        return Ok((l, r));
    }
    let ty = |e: &Expr| crate::describe::describe_expr(e, ctx.columns).map(|s| s.ty);
    let typed = |e: &Expr| {
        ty(e).and_then(|t| match t {
            DataType::TsVector | DataType::Bytes => Some(t),
            DataType::Bit(_) | DataType::BitVarying(_) => Some(DataType::BitVarying(0)),
            t => crate::conversions::array_element_type(t).map(|_| t),
        })
    };
    let read = |v: Value<'static>, t: DataType| {
        crate::conversions::coerce_value(v, t, "", 0).map_err(|e| EvalError::TypeMismatch {
            detail: alloc::format!("{e}"),
        })
    };
    match (typed(lhs), typed(rhs)) {
        (None, Some(t)) if untyped(lhs) => Ok((read(l, t)?, r)),
        (Some(t), None) if untyped(rhs) => Ok((l, read(r, t)?)),
        _ => Ok((l, r)),
    }
}
