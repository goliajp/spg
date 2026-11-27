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

/// A cast to a row type, `record` or a composite type: `Some(true)` for
/// an array of one.
fn row_type(e: &Expr, ctx: &EvalContext<'_>) -> Option<bool> {
    let Expr::Cast {
        target: spg_sql::ast::CastTarget::Named(n),
        ..
    } = e
    else {
        return None;
    };
    let row = |name: &str| {
        name.eq_ignore_ascii_case("record")
            || ctx.catalog.is_some_and(|cat| {
                cat.user_type_key(name)
                    .is_some_and(|k| cat.composite_types().contains_key(&k))
            })
    };
    // the parser writes `t[]` as `t_array`
    if row(n) {
        return Some(false);
    }
    n.strip_suffix("_array").filter(|b| row(b)).map(|_| true)
}

fn null_row(e: &Expr, ctx: &EvalContext<'_>) -> bool {
    row_type(e, ctx) == Some(false)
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
    // an array of rows takes a NULL row as an element; its type is not one
    // `declared` can name
    let with = super::binop::array_concat::with_element;
    match (l, r) {
        (Value::RecordArray(_), Value::Null) if null_row(rhs, ctx) => {
            return with(l, r, false).map(Ok);
        }
        (Value::Null, Value::RecordArray(_)) if null_row(lhs, ctx) => {
            return with(r, l, true).map(Ok);
        }
        // a NULL array of rows is an empty one
        (Value::Null, Value::Null)
            if (row_type(lhs, ctx) == Some(true) && row_type(rhs, ctx) == Some(false))
                || (row_type(lhs, ctx) == Some(false) && row_type(rhs, ctx) == Some(true)) =>
        {
            return Some(Ok(Value::RecordArray(alloc::vec![Value::Null])));
        }
        _ => {}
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

/// `array_append(arr, elem)` / `array_prepend(elem, arr)` by the
/// arguments' declared types: an untyped element takes the array's element
/// type, and with both values NULL the array is an empty one, as `||`
/// reads it, so the answer is `{NULL}`.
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
    // an untyped element is read as the array's element type; arrays held
    // as text take it as written
    if super::is_unknown_string_literal(elem)
        && let Some(t) = declared(arr, ctx).and_then(crate::conversions::array_element_type)
        && (crate::describe::numeric_rank(t).is_some()
            || matches!(
                t,
                DataType::Bool
                    | DataType::Date
                    | DataType::Time
                    | DataType::Timestamp
                    | DataType::Timestamptz
                    | DataType::Interval
            ))
    {
        let typed = Expr::Cast {
            expr: alloc::boxed::Box::new(elem.clone()),
            target: match t {
                // the named cast would not read the session zone
                DataType::Timestamptz => spg_sql::ast::CastTarget::Timestamptz,
                t => spg_sql::ast::CastTarget::Named(crate::default_text::type_name(t)),
            },
        };
        let args = if array_first {
            [arr.clone(), typed]
        } else {
            [typed, arr.clone()]
        };
        return Some(super::eval_function_call_arm(name, &args, row, ctx));
    }
    // over an array held as text the element is too, and the array keeps its type
    if super::is_unknown_string_literal(elem)
        && let Some(
            at @ (DataType::VarcharArray
            | DataType::JsonArray
            | DataType::JsonbArray
            | DataType::ElemArray(_)),
        ) = declared(arr, ctx)
    {
        let vals: Result<alloc::vec::Vec<_>, _> =
            args.iter().map(|a| super::eval_expr(a, row, ctx)).collect();
        let out = vals.and_then(|v| super::functions::apply_function(name, &v, ctx));
        return Some(out.map(|v| crate::elem_arrays::as_static_type(v, Some(at))));
    }
    if !declared(arr, ctx).is_some_and(is_array) || declared(elem, ctx).is_none() {
        return None;
    }
    let vals = (super::eval_expr(a, row, ctx), super::eval_expr(b, row, ctx));
    let (l, r) = match vals {
        (Ok(l), Ok(r)) => (l, r),
        (Err(e), _) | (_, Err(e)) => return Some(Err(e)),
    };
    let (l, r) = if array_first {
        (widened(l, &r, elem, ctx), r)
    } else {
        let r = widened(r, &l, elem, ctx);
        (l, r)
    };
    Some(match concat((a, &l), (b, &r), ctx) {
        Some(v) if l.is_null() && r.is_null() => v,
        _ => super::datetime_array::concat((a, &l), (b, &r), ctx)
            .map_or_else(|| super::functions::apply_function(name, &[l, r], ctx), Ok),
    })
}

/// `arr` as an array of `elem`'s declared type when that NULL element is a
/// wider number: `array_append(ARRAY[1], NULL::bigint)` is a `bigint[]`.
fn widened(
    arr: Value<'static>,
    el: &Value<'static>,
    elem: &Expr,
    ctx: &EvalContext<'_>,
) -> Value<'static> {
    let rank = crate::describe::numeric_rank;
    let to = declared(elem, ctx).map(|t| match t {
        DataType::Numeric { .. } => DataType::Numeric {
            precision: 0,
            scale: 0,
        },
        t => t,
    });
    let from = arr
        .data_type()
        .and_then(crate::conversions::array_element_type);
    match (to, from) {
        (Some(to), Some(from)) if el.is_null() && rank(from).is_some() && rank(to) > rank(from) => {
            crate::user_type_arrays::array_of(to)
                .and_then(|t| crate::conversions::coerce_value(arr.clone(), t, "", 0).ok())
                .unwrap_or(arr)
        }
        _ => arr,
    }
}
