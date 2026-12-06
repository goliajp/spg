//! The functions that read an array's dimensions, for a shaped array of
//! any rank: `array_dims`, `array_ndims`, `array_lower`, `array_upper`,
//! `array_length` and `cardinality`, as PostgreSQL 18.6 answers them. An
//! array with no elements has no dimensions.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ShapedArray, Value};

use crate::eval::EvalError;

pub(super) fn call(name: &str, args: &[Value<'_>]) -> Option<Result<Value<'static>, EvalError>> {
    // one dimension with its own bounds is answered where a plain array is
    let Some(Value::Shaped(a)) = args
        .first()
        .filter(|a| matches!(a, Value::Shaped(s) if s.dims.len() > 1))
    else {
        return None;
    };
    let empty = a.dims.iter().any(|&(_, n)| n == 0);
    let int = |n: i64| Value::Int(i32::try_from(n).unwrap_or(i32::MAX));
    let out = match name {
        "array_dims" if !empty => {
            let mut s = String::new();
            for &(lower, len) in &a.dims {
                s.push_str(&format!(
                    "[{lower}:{}]",
                    i64::from(lower) + i64::from(len) - 1
                ));
            }
            Value::text(s)
        }
        "array_ndims" if !empty => int(a.dims.len() as i64),
        "array_dims" | "array_ndims" => Value::Null,
        "cardinality" => int(a.dims.iter().map(|&(_, n)| i64::from(n)).product()),
        "array_lower" | "array_upper" | "array_length" => {
            let dim = match args.get(1)? {
                Value::Null => return Some(Ok(Value::Null)),
                Value::Int(n) => i64::from(*n),
                Value::SmallInt(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                _ => return None,
            };
            match dimension(a, dim).filter(|_| !empty) {
                None => Value::Null,
                Some((lower, len)) => int(match name {
                    "array_lower" => i64::from(lower),
                    "array_upper" => i64::from(lower) + i64::from(len) - 1,
                    _ => i64::from(len),
                }),
            }
        }
        _ => return None,
    };
    Some(Ok(out))
}

fn dimension(a: &ShapedArray, dim: i64) -> Option<(i32, u32)> {
    a.dims
        .get(usize::try_from(dim).ok()?.checked_sub(1)?)
        .copied()
}

/// The row-major position of `index` in an array of `dims`, one subscript
/// per dimension; `None` (the element is NULL) for a NULL subscript, one
/// out of bounds, or a count that is not the array's rank.
fn offset(dims: &[spg_storage::ArrayDim], index: &[Option<i64>]) -> Option<usize> {
    if index.len() != dims.len() {
        return None;
    }
    let mut at = 0usize;
    for (&(lower, len), i) in dims.iter().zip(index) {
        let k = usize::try_from(i.as_ref()?.checked_sub(i64::from(lower))?).ok()?;
        if k >= len as usize {
            return None;
        }
        at = at * len as usize + k;
    }
    Some(at)
}

/// A subscript's value as an integer; `None` for NULL.
pub(crate) fn subscript(v: &Value<'_>) -> Option<i64> {
    match v {
        Value::Int(n) => Some(i64::from(*n)),
        Value::SmallInt(n) => Some(i64::from(*n)),
        Value::BigInt(n) => Some(*n),
        _ => None,
    }
}

/// `a[i][j]…` where `a` has more dimensions, or the subscripts outnumber a
/// plain array's one: the element there, NULL where there is none.
pub(crate) fn element(a: &Value<'_>, index: &[Option<i64>]) -> Value<'static> {
    match a {
        Value::Shaped(s) => offset(&s.dims, index)
            .and_then(|at| crate::eval::values::array_element_at(&s.items, at))
            .unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

/// `a || b` and `array_cat(a, b)` where either has more than one dimension,
/// as PostgreSQL 18.6 joins them: an empty one is the other; two of one
/// rank join along the first dimension, which keeps the left's lower bound;
/// one of a rank less is a single entry of the first dimension, in front or
/// behind. The rest of their dimensions must agree. `None` for two arrays
/// of one dimension each.
pub(crate) fn cat(
    l: &Value<'static>,
    r: &Value<'static>,
) -> Option<Result<Value<'static>, EvalError>> {
    let rank = |v: &Value<'_>| match v {
        Value::Shaped(s) => s.dims.len(),
        v if crate::eval::values::array_2d_dims(v).is_some() => 2,
        _ => 1,
    };
    if rank(l) < 2 && rank(r) < 2 {
        return None;
    }
    let ((dl, il), (dr, ir)) = (crate::array_order::shape(l)?, crate::array_order::shape(r)?);
    if dl.is_empty() || dr.is_empty() {
        return Some(Ok(if dl.is_empty() { r.clone() } else { l.clone() }));
    }
    let refuse = |why: &str| {
        Err(EvalError::TypeMismatch {
            detail: format!("cannot concatenate incompatible arrays DETAIL: {why}"),
        })
    };
    let mut dims = if dl.len() == dr.len() {
        if dl[1..] != dr[1..] {
            return Some(refuse(
                "Arrays with differing element dimensions are not compatible for concatenation.",
            ));
        }
        let mut d = dl.clone();
        d[0].1 += dr[0].1;
        d
    } else if dl.len() == dr.len() + 1 && dl[1..] == dr[..] {
        dl.clone()
    } else if dr.len() == dl.len() + 1 && dr[1..] == dl[..] {
        dr.clone()
    } else {
        return Some(refuse(
            "Arrays with differing dimensions are not compatible for concatenation.",
        ));
    };
    if dl.len() != dr.len() {
        dims[0].1 += 1;
    }
    let items = crate::eval::binop::apply_binary(spg_sql::ast::BinOp::Concat, il, ir);
    Some(items.map(|items| Value::shaped(dims, items)))
}

/// A cast of `text` to `text[]` when it nests; text that does not read as
/// an array is refused whole, not by the row it fails in.
pub(crate) fn cast_nested_text(text: &str) -> Option<Result<Value<'static>, EvalError>> {
    let read = cast_deeper(text, spg_storage::DataType::TextArray).or_else(|| {
        cast_two_dimensions(text, |row| {
            crate::conversions::decode_text_array_literal(row)
                .map(Value::TextArray)
                .map_err(|_| EvalError::TypeMismatch {
                    detail: crate::conversions::malformed_array_literal(text),
                })
        })
    });
    // lists of nothing are no dimensions
    Some(read?.map(|v| match v {
        Value::TextArray2D(rows) if rows.iter().all(Vec::is_empty) => Value::TextArray(Vec::new()),
        v => v,
    }))
}

/// A cast of `text` to `int[]`, `bigint[]` or `text[]` (`ty`) when it nests
/// three levels or more, which the two-dimensional reading those casts make
/// first cannot hold: `'{{{1}}}'::int[]`.
pub(crate) fn cast_deeper(
    text: &str,
    ty: spg_storage::DataType,
) -> Option<Result<spg_storage::Value<'static>, crate::eval::EvalError>> {
    let rows = crate::eval::values::split_2d_rows(text)?;
    let deeper = |r: &String| {
        let inner = r.trim_start().strip_prefix('{');
        inner.is_some_and(|i| i.trim_start().starts_with('{'))
    };
    if !rows.iter().any(deeper) {
        return None;
    }
    let read = super::coerce_text(text, ty, "", 0)?;
    Some(read.map_err(|e| match e {
        crate::EngineError::Eval(e) => e,
        e => crate::eval::EvalError::TypeMismatch {
            detail: alloc::format!("{e}"),
        },
    }))
}

/// Cast a possibly-2-D array literal: parse each top-level row with `elem` (the
/// 1-D element decoder) and fold into a 2-D value; `None` when the literal is 1-D.
pub(crate) fn cast_two_dimensions(
    s: &str,
    elem: impl Fn(&str) -> Result<Value<'static>, EvalError>,
) -> Option<Result<Value<'static>, EvalError>> {
    let rows = crate::eval::values::split_2d_rows(s)?;
    let mut row_vals: Vec<Value<'static>> = Vec::with_capacity(rows.len());
    for r in &rows {
        match elem(r) {
            Ok(v) => row_vals.push(v),
            Err(e) => return Some(Err(e)),
        }
    }
    if !crate::replay_mode::older_release()
        && row_vals
            .iter()
            .all(|v| crate::eval::values::array_len(v) == Some(0))
    {
        return row_vals.into_iter().next().map(Ok);
    }
    Some(
        crate::eval::values::build_2d_from_rows(&row_vals).ok_or_else(|| EvalError::TypeMismatch {
            detail: crate::conversions::malformed_array_literal(s),
        }),
    )
}
