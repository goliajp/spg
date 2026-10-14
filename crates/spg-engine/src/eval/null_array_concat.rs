//! `||` with a NULL operand beside an array, by the operands' declared
//! types, as PostgreSQL 18.6 resolves it: a NULL array is an empty one
//! (`NULL::int[] || 7` is `{7}`), and a NULL element is appended or
//! prepended (`ARRAY[1] || NULL::int` is `{1,NULL}`). The values alone
//! cannot tell a NULL array from a NULL element.

use spg_sql::ast::Expr;
use spg_storage::{DataType, Value};

use super::{EvalContext, EvalError};

fn declared(e: &Expr, ctx: &EvalContext<'_>) -> Option<DataType> {
    if matches!(e, Expr::Literal(spg_sql::ast::Literal::Null)) {
        return None;
    }
    crate::describe::describe_expr_type(e, ctx.columns)
}

fn is_array(t: DataType) -> bool {
    crate::conversions::array_element_type(t).is_some()
}

/// An empty array of the array type `t`.
fn empty(t: DataType) -> Result<Value<'static>, EvalError> {
    crate::conversions::coerce_value(Value::TextArray(alloc::vec::Vec::new()), t, "", 0)
        .map_err(crate::plpgsql::errors::engine_to_eval)
}

/// Whether `lhs || rhs` names an array on either side, which the value
/// rules alone cannot finish when the other operand is NULL.
pub(crate) fn involves_array(lhs: &Expr, rhs: &Expr, ctx: &EvalContext<'_>) -> bool {
    [lhs, rhs]
        .into_iter()
        .any(|e| declared(e, ctx).is_some_and(is_array))
}

/// `lhs || rhs` when one value is NULL and the declared types say which
/// operand is the array; `None` leaves it to the value rules.
pub(super) fn concat(
    (lhs, l): (&Expr, &Value<'static>),
    (rhs, r): (&Expr, &Value<'static>),
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    if !(l.is_null() || r.is_null()) {
        return None;
    }
    let (lt, rt) = (declared(lhs, ctx)?, declared(rhs, ctx)?);
    let call = |f: &str, args: [Value<'static>; 2]| super::functions::apply_function(f, &args, ctx);
    match (is_array(lt), is_array(rt)) {
        // an element beside a NULL array is the array of it alone, a NULL
        // element beside an array goes in as NULL
        (true, false) if l.is_null() && r.is_null() => {
            Some(empty(lt).and_then(|a| call("array_append", [a, Value::Null])))
        }
        (false, true) if l.is_null() && r.is_null() => {
            Some(empty(rt).and_then(|a| call("array_prepend", [Value::Null, a])))
        }
        (true, false) => Some(call("array_append", [l.clone(), r.clone()])),
        (false, true) => Some(call("array_prepend", [l.clone(), r.clone()])),
        _ => None,
    }
}

/// `array_append(arr, elem)` / `array_prepend(elem, arr)` with both
/// values NULL, by the arguments' declared types, as `||` reads them: a
/// NULL array is an empty one, so the answer is `{NULL}`.
pub(super) fn append_call(
    name: &str,
    args: &[Expr],
    row: &spg_storage::Row<'static>,
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let [a, b] = args else {
        return None;
    };
    let array_first = if name.eq_ignore_ascii_case("array_append") {
        true
    } else if name.eq_ignore_ascii_case("array_prepend") {
        false
    } else {
        return None;
    };
    let (arr, elem) = if array_first { (a, b) } else { (b, a) };
    if !declared(arr, ctx).is_some_and(is_array) || declared(elem, ctx).is_none() {
        return None;
    }
    let vals = (super::eval_expr(a, row, ctx), super::eval_expr(b, row, ctx));
    let (l, r) = match vals {
        (Ok(l), Ok(r)) => (l, r),
        (Err(e), _) | (_, Err(e)) => return Some(Err(e)),
    };
    Some(match concat((a, &l), (b, &r), ctx) {
        Some(v) if l.is_null() && r.is_null() => v,
        _ => super::functions::apply_function(name, &[l, r], ctx),
    })
}
