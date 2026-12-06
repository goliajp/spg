//! An operator over an untyped literal: the literal read as the operand type
//! of the operator PostgreSQL resolves (`tz + '1 hour'` adds an interval),
//! and an arithmetic error over it told as PostgreSQL tells it.

use spg_sql::ast::{BinOp, Expr};
use spg_storage::Value;

use super::{EvalContext, EvalError, is_unknown_string_literal};
use crate::default_text::untyped_operand;

/// An untyped literal among `l` and `r` read as the operand type of the
/// operator `op` resolves to.
pub(super) fn typed_by_operator(
    op: BinOp,
    lhs: &Expr,
    rhs: &Expr,
    l: &mut Value<'static>,
    r: &mut Value<'static>,
    ctx: &EvalContext<'_>,
) -> Result<(), EvalError> {
    let left = match (
        is_unknown_string_literal(lhs),
        is_unknown_string_literal(rhs),
    ) {
        (true, false) => true,
        (false, true) => false,
        _ => return Ok(()),
    };
    let (lit, other) = if left { (l, rhs) } else { (r, lhs) };
    let target = crate::describe::describe_expr_type(other, ctx.columns)
        .map(crate::system_catalog::pg_type_oid)
        .and_then(|t| untyped_operand(&alloc::format!("{op}"), t, left))
        .and_then(crate::conversions::regtype_oid_to_name)
        .and_then(crate::bind_params::target_of);
    if let Some(target) = target
        && matches!(lit, Value::Text(_))
    {
        *lit = super::cast::cast_value(core::mem::replace(lit, Value::Null), target)?;
    }
    Ok(())
}

/// `l op r` with an untyped literal on one side.
#[inline(never)]
pub(super) fn apply(
    op: BinOp,
    lhs: &Expr,
    rhs: &Expr,
    l: Value<'static>,
    r: Value<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let (mut l, mut r) = (l, r);
    typed_by_operator(op, lhs, rhs, &mut l, &mut r, ctx)?;
    // `timestamptz ± interval` steps in the session zone once the literal is an interval
    if matches!(op, BinOp::Add | BinOp::Sub)
        && let Some(out) = super::tstz_interval_hook(op, lhs, rhs, &l, &r, ctx)?
    {
        return Ok(out);
    }
    if let Some(v) = super::binop::vectors::literal_beside_typed(op, (lhs, &l), (rhs, &r)) {
        return v;
    }
    super::binop::apply_binary(op, l, r)
        .map_err(|e| unknown_literal_operand_error(e, lhs, rhs, ctx))
}

/// [`super::unknown_literal_cmp_error`], reading the other side's type from the
/// expression: the arithmetic path moved its values on, and keeping copies
/// grew `eval_expr`'s frame past the stack-depth guard.
#[inline(never)]
fn unknown_literal_operand_error(
    err: EvalError,
    lhs: &Expr,
    rhs: &Expr,
    ctx: &EvalContext<'_>,
) -> EvalError {
    let EvalError::TypeMismatch { detail } = &err else {
        return err;
    };
    if !detail.starts_with("operator does not exist")
        && !detail.starts_with("cannot convert text to")
        && !detail.starts_with("NUMERIC op against non-numeric")
    {
        return err;
    }
    let numeric = |t: spg_storage::DataType| {
        matches!(
            t,
            spg_storage::DataType::SmallInt
                | spg_storage::DataType::Int
                | spg_storage::DataType::BigInt
                | spg_storage::DataType::Float
                | spg_storage::DataType::Real
                | spg_storage::DataType::Numeric { .. }
        )
    };
    let text_of = |e: &Expr| match e {
        Expr::Literal(spg_sql::ast::Literal::String(t)) => Some(t.clone()),
        _ => None,
    };
    for (lit, other) in [(lhs, rhs), (rhs, lhs)] {
        if !is_unknown_string_literal(lit) {
            continue;
        }
        let Some(text) = text_of(lit) else { continue };
        let Some(ty) = crate::describe::describe_expr_type(other, ctx.columns) else {
            continue;
        };
        if !numeric(ty) {
            continue;
        }
        return EvalError::TypeMismatch {
            detail: alloc::format!(
                "invalid input syntax for type {}: \"{text}\"",
                crate::conversions::pg_type_name_for_error(ty)
            ),
        };
    }
    err
}
