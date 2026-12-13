//! 9.2.0 — arrays whose subscripts do not start at 1: the `[lo:hi]=` an
//! array's text may open with, the same prefix written back, and the lower
//! bound subscripts and the bound functions read. As PostgreSQL 18.6:
//! `'[0:1]={1,2}'::int[]`, `array_lower` 0, `[0]` its first element.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{DataType, ShapedArray, Value};

use crate::EngineError;
use crate::eval::EvalError;

pub(crate) mod assignment;
pub(crate) mod dims;
pub(crate) use dims::{element, subscript};
mod nested;
pub use nested::dimension_input_error;
pub(crate) use nested::{LiteralShape, MAX_DIMS, TOO_DEEP};

fn malformed(text: &str, detail: &str) -> String {
    format!("malformed array literal: \"{text}\" DETAIL: {detail}")
}

fn err(detail: String) -> EngineError {
    EngineError::Eval(EvalError::TypeMismatch { detail })
}

/// `text` as an array of type `expected` when it opens with dimensions:
/// its contents read as a plain array, then given that shape.
pub(crate) fn coerce_text(
    text: &str,
    expected: DataType,
    col_name: &str,
    position: usize,
) -> Option<Result<Value<'static>, EngineError>> {
    let parsed = nested::parse(text, LiteralShape::NestedBraces)?;
    Some(parsed.map_err(err).and_then(|(dims, body)| {
        let items = crate::conversions::coerce_value(
            Value::text(body.clone()),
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
        if have != Some(want) {
            return Err(err(malformed(
                text,
                "Specified array dimensions do not match array contents.",
            )));
        }
        Ok(input_shape(dims, items))
    }))
}

/// A shaped array's text: its dimensions, then its elements.
pub(crate) fn text(a: &ShapedArray, style: &crate::eval::RenderStyle) -> String {
    let mut out = String::new();
    // no elements is `{}` whatever the bounds (an empty vector's array)
    if a.dims.iter().any(|&(_, n)| n == 0) {
        return crate::eval::values::value_to_text_styled(&a.items, style);
    }
    // bounds are written only where one does not start at 1
    if a.dims.iter().any(|&(lower, _)| lower != 1) {
        for &(lower, len) in &a.dims {
            out.push_str(&format!(
                "[{lower}:{}]",
                i64::from(lower) + i64::from(len) - 1
            ));
        }
        out.push('=');
    }
    let flat = crate::eval::values::value_to_text_styled(&a.items, style);
    let lens: Vec<u32> = a.dims.iter().map(|&(_, n)| n).collect();
    out.push_str(&nested::render(&lens, &flat));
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
fn shapeable_target(target: &spg_sql::ast::CastTarget) -> Option<DataType> {
    use spg_sql::ast::CastTarget as C;
    let ty = match target {
        C::TextArray => DataType::TextArray,
        C::IntArray => DataType::IntArray,
        C::BigIntArray => DataType::BigIntArray,
        C::Named(n) => crate::conversions::type_name_to_data_type(n)?,
        _ => return None,
    };
    spg_storage::shapeable(ty).then_some(ty)
}

/// A cast to an array type of text that opens with dimensions, or of a
/// shaped array: the contents cast as a plain array would be, the shape
/// kept. `Err` hands any other value back.
pub(crate) fn cast(
    v: Value<'static>,
    target: &spg_sql::ast::CastTarget,
    mysql: bool,
) -> Result<Result<Value<'static>, EvalError>, Value<'static>> {
    if shapeable_target(target).is_none() {
        return Err(v);
    }
    reshape(v, LiteralShape::ExplicitBounds, |items| {
        crate::eval::cast::cast_value_ref_in(items, target, mysql)
    })
}

pub(crate) fn reshape_regclass(
    v: Value<'static>,
    mut elements: impl FnMut(Value<'static>) -> Result<Value<'static>, EvalError>,
) -> Result<Value<'static>, EvalError> {
    let shape = if crate::replay_mode::legacy_diagnostics() {
        // old regclass[] used the flat text[] reader and its error
        if let Value::Text(text) = &v
            && starts_with_shape(text)
        {
            return Err(EvalError::Raised {
                sqlstate: "42883".into(),
                message: format!("malformed array literal: \"{text}\""),
            });
        }
        LiteralShape::ExplicitBounds
    } else {
        LiteralShape::NestedBraces
    };
    reshape(v, shape, &mut elements).unwrap_or_else(elements)
}

fn starts_with_shape(text: &str) -> bool {
    let text = text.trim_start();
    text.starts_with('[')
        || text
            .strip_prefix('{')
            .is_some_and(|body| body.trim_start().starts_with('{'))
}

/// [`cast`] with the plain array cast given as `elements`.
pub(crate) fn reshape(
    v: Value<'static>,
    literal_shape: LiteralShape,
    mut elements: impl FnMut(Value<'static>) -> Result<Value<'static>, EvalError>,
) -> Result<Result<Value<'static>, EvalError>, Value<'static>> {
    let mismatch = |detail| EvalError::TypeMismatch { detail };
    match v {
        Value::Shaped(a) => {
            let ShapedArray { dims, items } = *a;
            Ok(elements(items).map(|items| Value::shaped(dims, items)))
        }
        Value::Text(s) => match nested::parse(&s, literal_shape) {
            None => Err(Value::Text(s)),
            Some(Err(detail)) => Ok(Err(mismatch(detail))),
            Some(Ok((dims, body))) => Ok((|| {
                let items = elements(Value::text(body.clone())).map_err(|e| match e {
                    EvalError::TypeMismatch { detail } => {
                        mismatch(detail.replace(&format!("\"{body}\""), &format!("\"{s}\"")))
                    }
                    e => e,
                })?;
                let want: u64 = dims.iter().map(|&(_, n)| u64::from(n)).product();
                let have = crate::eval::values::array_len(&items).map(|n| n as u64);
                if have != Some(want) {
                    return Err(mismatch(malformed(
                        &s,
                        "Specified array dimensions do not match array contents.",
                    )));
                }
                Ok(input_shape(dims, items))
            })()),
        },
        // a two-dimensional value keeps its shape through the cast of its elements
        v if crate::eval::values::array_2d_dims(&v).is_some() => {
            let (dims, items) = crate::array_order::shape(&v).ok_or(v)?;
            Ok(elements(items).map(|items| Value::shaped(dims, items)))
        }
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

fn input_shape(dims: Vec<spg_storage::ArrayDim>, items: Value<'static>) -> Value<'static> {
    if dims.iter().any(|&(_, n)| n == 0) && !crate::replay_mode::older_release() {
        return items;
    }
    Value::shaped(dims, items)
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
    if op == B::Concat
        && let Some(out) = dims::cat(l, r)
    {
        return Some(out);
    }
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
    if let Some(out) = dims::call(name, args) {
        return Some(out);
    }
    if let ("array_cat", [l, r]) = (name, args)
        && let Some(out) = dims::cat(&l.clone().into_owned(), &r.clone().into_owned())
    {
        return Some(out);
    }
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
