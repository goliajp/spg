//! An arithmetic error over an untyped literal, told as PostgreSQL tells it.

use spg_sql::ast::Expr;

use super::{EvalContext, EvalError, is_unknown_string_literal};

/// [`super::unknown_literal_cmp_error`], reading the other side's type from the
/// expression: the arithmetic path moved its values on, and keeping copies
/// grew `eval_expr`'s frame past the stack-depth guard.
#[inline(never)]
pub(super) fn unknown_literal_operand_error(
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
