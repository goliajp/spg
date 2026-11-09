//! 9.2.0 — arrays whose subscripts do not start at 1: the `[lo:hi]=` an
//! array's text may open with, the same prefix written back, and the lower
//! bound subscripts and the bound functions read. As PostgreSQL 18.6:
//! `'[0:1]={1,2}'::int[]`, `array_lower` 0, `[0]` its first element.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ArrayDim, DataType, ShapedArray, Value};

use crate::EngineError;
use crate::eval::EvalError;

fn malformed(text: &str, detail: &str) -> String {
    format!("malformed array literal: \"{text}\" DETAIL: {detail}")
}

fn err(detail: String) -> EngineError {
    EngineError::Eval(EvalError::TypeMismatch { detail })
}

/// The dimensions `text` opens with and the contents after the `=`;
/// `None` when it opens with none.
fn split_dims(text: &str) -> Option<Result<(Vec<ArrayDim>, &str), String>> {
    let mut t = text.trim_start();
    if !t.starts_with('[') {
        return None;
    }
    let mut dims = Vec::new();
    Some(loop {
        let Some(rest) = t.strip_prefix('[') else {
            break match t.trim_start().strip_prefix('=') {
                None => Err(malformed(text, "Missing \"=\" after array dimensions.")),
                Some(body) if !body.trim_start().starts_with('{') => {
                    Err(malformed(text, "Array contents must start with \"{\"."))
                }
                Some(body) => Ok((dims, body.trim_start())),
            };
        };
        let (first, rest) = bound(rest);
        let Some(first) = first else {
            break Err(malformed(
                text,
                "\"[\" must introduce explicitly-specified array dimensions.",
            ));
        };
        let (lower, upper, rest) = match rest.strip_prefix(':') {
            Some(after) => match bound(after) {
                (Some(upper), rest) => (first, upper, rest),
                (None, _) => break Err(malformed(text, "Missing array dimension value.")),
            },
            None => (Ok(1), first, rest),
        };
        let (Ok(lower), Ok(upper)) = (lower, upper) else {
            break Err(String::from("array bound is out of integer range"));
        };
        let Some(after) = rest.strip_prefix(']') else {
            break Err(malformed(text, "Missing \"]\" after array dimensions."));
        };
        if upper < lower {
            break Err(String::from("upper bound cannot be less than lower bound"));
        }
        if upper == i32::MAX {
            break Err(format!("array upper bound is too large: {upper}"));
        }
        dims.push((lower, (i64::from(upper) - i64::from(lower) + 1) as u32));
        t = after;
    })
}

/// A signed integer at the start of `s`, `Err` past i32, and what follows it.
fn bound(s: &str) -> (Option<Result<i32, ()>>, &str) {
    let sign = usize::from(s.starts_with(['-', '+']));
    let digits = s[sign..].bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return (None, s);
    }
    let end = sign + digits;
    (Some(s[..end].parse::<i32>().map_err(|_| ())), &s[end..])
}

/// `text` as an array of type `expected` when it opens with dimensions:
/// its contents read as a plain array, then given that shape.
pub(crate) fn coerce_text(
    text: &str,
    expected: DataType,
    col_name: &str,
    position: usize,
) -> Option<Result<Value<'static>, EngineError>> {
    let parsed = split_dims(text)?;
    Some(parsed.map_err(err).and_then(|(dims, body)| {
        let items = crate::conversions::coerce_value(
            Value::text(String::from(body)),
            expected,
            col_name,
            position,
        )
        .map_err(|e| match e {
            EngineError::Eval(EvalError::TypeMismatch { detail }) => {
                err(detail.replace(&format!("\"{body}\""), &format!("\"{text}\"")))
            }
            e => e,
        })?;
        let want: u64 = dims.iter().map(|&(_, n)| u64::from(n)).product();
        let have = crate::eval::values::array_len(&items).map(|n| n as u64);
        if dims.len() != 1 || have != Some(want) {
            return Err(err(malformed(
                text,
                "Specified array dimensions do not match array contents.",
            )));
        }
        Ok(Value::shaped(dims, items))
    }))
}

/// A shaped array's text: its dimensions, then its elements.
pub(crate) fn text(a: &ShapedArray, style: &crate::eval::RenderStyle) -> String {
    let mut out = String::new();
    // no elements is `{}` whatever the bounds (an empty vector's array)
    if a.dims.iter().any(|&(_, n)| n == 0) {
        return crate::eval::values::value_to_text_styled(&a.items, style);
    }
    for &(lower, len) in &a.dims {
        out.push_str(&format!(
            "[{lower}:{}]",
            i64::from(lower) + i64::from(len) - 1
        ));
    }
    out.push('=');
    out.push_str(&crate::eval::values::value_to_text_styled(&a.items, style));
    out
}

/// An array's lowest subscript in its first dimension: 1, 0 for PG's
/// catalog vectors (`indkey`), or what a shaped array says.
pub(crate) fn lower_bound(v: &Value) -> i32 {
    match v {
        Value::Shaped(a) => a.dims[0].0,
        Value::Int2Vector(_) | Value::OidVector(_) => 0,
        _ => 1,
    }
}

/// The array type a cast target names, when a shape can be given to it.
fn shapeable_target(target: &spg_sql::ast::CastTarget) -> bool {
    use spg_sql::ast::CastTarget as C;
    let ty = match target {
        C::TextArray => DataType::TextArray,
        C::IntArray => DataType::IntArray,
        C::BigIntArray => DataType::BigIntArray,
        C::Named(n) => match crate::conversions::type_name_to_data_type(n) {
            Some(ty) => ty,
            None => return false,
        },
        _ => return false,
    };
    spg_storage::shapeable(ty)
}

/// A cast to an array type of text that opens with dimensions, or of a
/// shaped array: the contents cast as a plain array would be, the shape
/// kept. `Err` hands any other value back.
pub(crate) fn cast(
    v: Value<'static>,
    target: &spg_sql::ast::CastTarget,
    mysql: bool,
) -> Result<Result<Value<'static>, EvalError>, Value<'static>> {
    if !shapeable_target(target) {
        return Err(v);
    }
    reshape(v, |items| {
        crate::eval::cast::cast_value_ref_in(items, target, mysql)
    })
}

/// [`cast`] with the plain array cast given as `elements`.
pub(crate) fn reshape(
    v: Value<'static>,
    elements: impl Fn(Value<'static>) -> Result<Value<'static>, EvalError>,
) -> Result<Result<Value<'static>, EvalError>, Value<'static>> {
    let mismatch = |detail| EvalError::TypeMismatch { detail };
    match v {
        Value::Shaped(a) => {
            let ShapedArray { dims, items } = *a;
            Ok(elements(items).map(|items| Value::shaped(dims, items)))
        }
        Value::Text(s) => match split_dims(&s) {
            None => Err(Value::Text(s)),
            Some(Err(detail)) => Ok(Err(mismatch(detail))),
            Some(Ok((dims, body))) => Ok((|| {
                let items = elements(Value::text(String::from(body))).map_err(|e| match e {
                    EvalError::TypeMismatch { detail } => {
                        mismatch(detail.replace(&format!("\"{body}\""), &format!("\"{s}\"")))
                    }
                    e => e,
                })?;
                let want: u64 = dims.iter().map(|&(_, n)| u64::from(n)).product();
                let have = crate::eval::values::array_len(&items).map(|n| n as u64);
                if dims.len() != 1 || have != Some(want) {
                    return Err(mismatch(malformed(
                        &s,
                        "Specified array dimensions do not match array contents.",
                    )));
                }
                Ok(Value::shaped(dims, items))
            })()),
        },
        // a catalog vector counts from 0 (`proargtypes::oid[]` is `[0:1]={23,25}`)
        Value::OidVector(items) => Ok(from_vector(
            elements(Value::BigIntArray(
                items.iter().map(|&n| Some(i64::from(n))).collect(),
            )),
            items.len(),
        )),
        Value::Int2Vector(items) => Ok(from_vector(
            elements(Value::SmallIntArray(
                items.iter().map(|&n| Some(n)).collect(),
            )),
            items.len(),
        )),
        v => Err(v),
    }
}

fn from_vector(
    items: Result<Value<'static>, EvalError>,
    len: usize,
) -> Result<Value<'static>, EvalError> {
    let len = u32::try_from(len).expect("a vector's length fits in u32");
    items.map(|items| Value::shaped(alloc::vec![(0, len)], items))
}

/// A one-dimensional shaped array as its plain array and its lower bound.
fn plain(v: &Value<'_>) -> Option<(Value<'static>, i32)> {
    match v {
        Value::Shaped(a) if a.dims.len() == 1 => Some((a.items.clone(), a.dims[0].0)),
        _ => None,
    }
}

/// `items` given the lower bound `lower`.
fn rebased(items: Value<'static>, lower: i32) -> Value<'static> {
    match crate::eval::values::array_len(&items) {
        Some(n) if n > 0 => Value::shaped(alloc::vec![(lower, n as u32)], items),
        _ => items,
    }
}

/// An operator with a shaped array on either side: `||` keeps the lower
/// bound of the array it extends (the left one when both are), the
/// containment operators read only the elements. `None` for anything else.
pub(crate) fn binary(
    op: spg_sql::ast::BinOp,
    l: &Value<'static>,
    r: &Value<'static>,
) -> Option<Result<Value<'static>, EvalError>> {
    use spg_sql::ast::BinOp as B;
    if !matches!(
        op,
        B::Concat | B::JsonContains | B::JsonContainedBy | B::InetOverlap
    ) {
        return None;
    }
    let (pl, pr) = (plain(l), plain(r));
    if pl.is_none() && pr.is_none() {
        return None;
    }
    let lower = |v: &Value<'_>| lower_bound(v);
    let is_array = |v: &Value<'_>| crate::eval::values::array_len(v).is_some();
    let keep = match (is_array(l), is_array(r)) {
        (true, true) if crate::eval::values::array_len(l) == Some(0) => lower(r),
        (true, _) => lower(l),
        _ => lower(r),
    };
    let (l2, r2) = (
        pl.map_or_else(|| l.clone(), |(v, _)| v),
        pr.map_or_else(|| r.clone(), |(v, _)| v),
    );
    let out = crate::eval::binop::apply_binary(op, l2, r2);
    Some(if op == B::Concat {
        out.map(|v| rebased(v, keep))
    } else {
        out
    })
}

/// The array functions that keep a shape: the result given the lower bound
/// PostgreSQL gives it. `None` when no argument is shaped.
pub(crate) fn call(
    name: &str,
    args: &[Value<'_>],
    ctx: &crate::eval::EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    // `array_fill(v, dims, lower bounds)`, one dimension: the fill moved to its bound
    if name == "array_fill"
        && let [_, Value::IntArray(dims), Value::IntArray(lower)] = args
        && let ([_], [Some(lower)]) = (dims.as_slice(), lower.as_slice())
    {
        return Some(
            crate::eval::functions::apply_function(name, &args[..2], ctx)
                .map(|v| rebased(v, *lower)),
        );
    }
    let from = match name {
        "array_append" | "array_remove" | "array_replace" | "array_cat" | "array_reverse"
        | "array_sort" | "array_shuffle" | "trim_array" => 0,
        "array_prepend" => 1,
        _ => return None,
    };
    if !args.iter().any(|a| plain(a).is_some()) {
        return None;
    }
    let keep = match name {
        "array_cat" if crate::eval::values::array_len(&args[0]) == Some(0) => lower_bound(&args[1]),
        // trimming is a slice, which counts from 1
        "trim_array" => 1,
        _ => lower_bound(args.get(from)?),
    };
    let args: Vec<Value<'static>> = args
        .iter()
        .map(|a| plain(a).map_or_else(|| a.clone().into_owned(), |(v, _)| v))
        .collect();
    Some(crate::eval::functions::apply_function(name, &args, ctx).map(|v| rebased(v, keep)))
}
