//! `array_agg` over arrays: PostgreSQL stacks them into one more
//! dimension.

use alloc::format;
use alloc::vec::Vec;

use spg_storage::Value;

use crate::eval::EvalError;

/// Can `array_agg` take `v` beside `items`? Arrays stack into one more
/// dimension, so they must all be there, be non-empty and agree in length;
/// PostgreSQL 18.6's refusals, word for word.
pub(crate) fn stackable(items: &[Value<'static>], v: &Value<'_>) -> Result<(), EvalError> {
    let refuse = |what: &str| {
        Err(EvalError::TypeMismatch {
            detail: format!("cannot accumulate {what}"),
        })
    };
    crate::zero_dates::refuse(core::slice::from_ref(v))?;
    match (shape(v), items.first()) {
        (Some(s), _) if s.iter().product::<u32>() == 0 => refuse("empty arrays"),
        (Some(_), _) if items.iter().any(|i| matches!(i, Value::Null)) => refuse("null arrays"),
        (Some(s), Some(first)) if shape(first).as_ref() != Some(&s) => {
            refuse("arrays of different dimensionality")
        }
        (None, _) if matches!(v, Value::Null) && items.iter().any(|i| shape(i).is_some()) => {
            refuse("null arrays")
        }
        _ => Ok(()),
    }
}

/// An array's length in each dimension; `None` for anything else.
fn shape(v: &Value<'_>) -> Option<Vec<u32>> {
    if let Some(m) = v.matrix_as_shaped() {
        return shape(&m);
    }
    match v {
        Value::Shaped(a) => Some(a.dims.iter().map(|&(_, n)| n).collect()),
        v => crate::eval::values::array_len(v).map(|n| alloc::vec![n as u32]),
    }
}

/// `array_agg` of an array-typed argument refuses a NULL even where no
/// array came before it, which the values alone cannot show.
pub(crate) fn null_refused(
    name: &str,
    arg_is_array: bool,
    items: &[Value<'static>],
) -> Result<(), EvalError> {
    if name == "array_agg" && arg_is_array && items.iter().any(|i| matches!(i, Value::Null)) {
        return Err(EvalError::TypeMismatch {
            detail: "cannot accumulate null arrays".into(),
        });
    }
    Ok(())
}

/// Whether an `array_agg` of `arg` stacks arrays: its argument is one.
pub(crate) fn stacks(arg: Option<&spg_sql::ast::Expr>, cols: &[spg_storage::ColumnSchema]) -> bool {
    arg.and_then(|a| crate::describe::describe_expr_type(a, cols))
        .and_then(crate::conversions::array_element_type)
        .is_some()
}

/// `array_agg` over arrays: one more dimension, of the inputs' own element
/// type, as its two-dimensional form where SPG has one. `None` when the
/// inputs are not all arrays.
pub(crate) fn stacked(items: &[Value<'static>]) -> Option<Value<'static>> {
    macro_rules! rows {
        ($variant:ident) => {
            items
                .iter()
                .map(|i| match i {
                    Value::$variant(r) => Some(r.clone()),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()
        };
    }
    if !items.iter().all(|i| shape(i).is_some()) {
        return None;
    }
    // a matrix in an older two-dimensional form stacks as its shaped array
    if items.iter().any(|i| i.matrix_as_shaped().is_some()) {
        let rows: Vec<_> = items
            .iter()
            .map(|i| i.matrix_as_shaped().unwrap_or_else(|| i.clone()))
            .collect();
        return stacked(&rows);
    }
    if let Some(r) = rows!(IntArray) {
        return Some(Value::IntArray2D(r));
    }
    if let Some(r) = rows!(BigIntArray) {
        return Some(Value::BigIntArray2D(r));
    }
    if let Some(r) = rows!(BoolArray) {
        return Some(Value::BoolArray2D(r));
    }
    if let Some(r) = rows!(TextArray) {
        return Some(Value::TextArray2D(r));
    }
    // the rows' elements one after another, under one more dimension
    let parts = |v: &Value<'static>| match v {
        Value::Shaped(a) => (a.dims.clone(), a.items.clone()),
        v => {
            let n = crate::eval::values::array_len(v).unwrap_or(0) as u32;
            (alloc::vec![(1, n)], v.clone())
        }
    };
    let (inner, mut flat) = parts(items.first()?);
    for item in &items[1..] {
        let (dims, next) = parts(item);
        if dims != inner {
            return None;
        }
        flat = crate::eval::binop::apply_binary(spg_sql::ast::BinOp::Concat, flat, next).ok()?;
    }
    let mut dims = alloc::vec![(1, items.len() as u32)];
    dims.extend(inner);
    Some(Value::shaped(dims, flat))
}

/// `ARRAY[a, b, …]` of arrays that each have two dimensions or more: one
/// more dimension above theirs, which must agree. `None` when not every
/// element is such an array.
pub(crate) fn of_matrices(vals: &[Value<'static>]) -> Option<Result<Value<'static>, EvalError>> {
    let matrix = |v: &Value<'static>| match v {
        Value::Shaped(a) if a.dims.len() > 1 => Some(v.clone()),
        v => v.matrix_as_shaped(),
    };
    let rows = vals.iter().map(matrix).collect::<Option<Vec<_>>>()?;
    if rows.is_empty() {
        return None;
    }
    let rank = shape(&rows[0])?.len() + 1;
    if rank > crate::array_shape::MAX_DIMS && !crate::replay_mode::older_release() {
        return Some(Err(EvalError::Raised {
            sqlstate: "54000".into(),
            message: format!(
                "number of array dimensions ({rank}) exceeds the maximum allowed ({})",
                crate::array_shape::MAX_DIMS
            ),
        }));
    }
    Some(stacked(&rows).ok_or_else(mismatched_dimensions))
}

/// PostgreSQL's refusal of `ARRAY[a, b]` whose elements differ in shape.
pub(crate) fn mismatched_dimensions() -> EvalError {
    EvalError::Raised {
        sqlstate: "2202E".into(),
        message: "multidimensional arrays must have array expressions with matching dimensions"
            .into(),
    }
}

pub(crate) fn operand_type(
    expr: &spg_sql::ast::Expr,
    cols: &[spg_storage::ColumnSchema],
) -> Option<spg_storage::DataType> {
    crate::describe::describe_expr_type(expr, cols)
        .filter(|t| crate::conversions::array_element_type(*t).is_some())
}

pub(crate) fn has_array_operand(items: &[spg_sql::ast::Expr]) -> bool {
    items.iter().any(|item| {
        matches!(item, spg_sql::ast::Expr::Array(_)) || operand_type(item, &[]).is_some()
    })
}

/// `ARRAY[a, b, …]` of arrays where some are empty or NULL: NULL counts
/// as empty, all of them empty is an empty array of their type, and an
/// empty one beside a non-empty one is refused, as PostgreSQL 18.6 does.
/// `None` when every element is a non-empty array, or they are not arrays.
pub(crate) fn of_arrays(
    items: &[spg_sql::ast::Expr],
    vals: &mut [Value<'static>],
    cols: &[spg_storage::ColumnSchema],
) -> Option<Result<Value<'static>, EvalError>> {
    let array_typed = |e: &spg_sql::ast::Expr| operand_type(e, cols);
    let ty = items.iter().find_map(array_typed)?;
    // an untyped literal beside arrays is one of them (`ARRAY['{}'::int[], '{}']`)
    for (e, v) in items.iter().zip(vals.iter_mut()) {
        if matches!(
            e,
            spg_sql::ast::Expr::Literal(spg_sql::ast::Literal::String(_))
        ) {
            match crate::conversions::coerce_value(v.clone(), ty, "", 0) {
                Ok(read) => *v = read,
                Err(e) => {
                    return Some(Err(EvalError::TypeMismatch {
                        detail: format!("{e}"),
                    }));
                }
            }
        }
    }
    let vals = &*vals;
    let empty = |v: &Value<'_>| v.is_null() || shape(v).is_some_and(|s| s.contains(&0));
    let null_literal = |e: &spg_sql::ast::Expr| {
        matches!(
            e,
            spg_sql::ast::Expr::Literal(
                spg_sql::ast::Literal::Null | spg_sql::ast::Literal::String(_)
            )
        )
    };
    if !vals.iter().any(empty)
        || !items
            .iter()
            .all(|e| array_typed(e).is_some() || null_literal(e))
    {
        return None;
    }
    Some(if vals.iter().all(empty) {
        crate::conversions::coerce_value(Value::text(alloc::string::String::from("{}")), ty, "", 0)
            .map_err(|e| EvalError::TypeMismatch {
                detail: format!("{e}"),
            })
    } else {
        Err(mismatched_dimensions())
    })
}
