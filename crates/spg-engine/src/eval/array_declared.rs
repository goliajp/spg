//! `ARRAY[…]` of elements whose values do not say their type: a varchar,
//! a json and a jsonb, a bit string, an oid. PostgreSQL 18.6 types the
//! array by its elements' type (`ARRAY['x'::varchar]` is `character
//! varying[]`), which here is the elements' declared one; so is an array
//! of typed NULLs (`ARRAY[NULL::int]` is `integer[]`).

use spg_sql::ast::{Expr, Literal};
use spg_storage::{DataType, Row, Value};

use super::{EvalContext, EvalError};

/// `v`, built from `items` as a text array, as the array of the type every
/// typed element declares when that array too holds its elements as text;
/// an untyped literal or a NULL takes that type too.
/// `ARRAY[items]` over `row`, out of line to keep the evaluator's frame small.
#[inline(never)]
pub(super) fn evaluated(
    items: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    declared(items, super::eval_array_arm(items, row, ctx)?, ctx)
}

fn declared(
    items: &[Expr],
    v: Value<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    if !matches!(v, Value::TextArray(_)) {
        return Ok(v);
    }
    let mut typed = (items.iter())
        .filter(|e| {
            !matches!(e, Expr::Literal(Literal::Null)) && !super::is_unknown_string_literal(e)
        })
        .map(|e| crate::describe::describe_expr_type(e, ctx.columns));
    let Some(Some(first)) = typed.next() else {
        return Ok(v);
    };
    if !typed.all(|t| t == Some(first)) {
        return Ok(v);
    }
    // only an array that holds its elements as text, as this one does, or
    // one of NULLs alone, which fell to text for want of a value to type it
    let all_null = matches!(&v, Value::TextArray(items) if items.iter().all(Option::is_none));
    match crate::user_type_arrays::array_of(first) {
        Some(
            array @ (DataType::VarcharArray
            | DataType::JsonArray
            | DataType::JsonbArray
            | DataType::ElemArray(_)),
        ) => {
            crate::conversions::coerce_value(v, array, "", 0).map_err(crate::range_user::eval_error)
        }
        // read back from its text form, the way a stored `'{NULL}'` is
        Some(array) if all_null => {
            let text = Value::text(super::value_to_text(&v));
            crate::conversions::coerce_value(text, array, "", 0)
                .map_err(crate::range_user::eval_error)
        }
        _ => Ok(v),
    }
}
