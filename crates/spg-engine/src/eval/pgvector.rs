//! pgvector 0.8's functions over `vector`, `halfvec` and `bit`, and its
//! distance operators `<->`, `<#>`, `<=>`, `<+>`, `<~>`, `<%>`, with the
//! overload PostgreSQL picks for a call's argument types. Values and
//! refusals match PG 18 with pgvector 0.8.7.

mod arrays;
mod kernels;
mod signatures;

pub(crate) use arrays::{from_array, real_of_numeric};

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, CastTarget, Expr, Literal};
use spg_storage::halfvec::HalfVector;
use spg_storage::{ColumnSchema, DataType, Value, VecEncoding};

use crate::eval::EvalError;
use kernels::Layout;
use signatures::{P, R, Refusal};

pub(super) fn error(sqlstate: &'static str, message: String) -> EvalError {
    EvalError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    }
}

fn type_name(half: bool) -> &'static str {
    if half { "halfvec" } else { "vector" }
}

/// Whether `name` is one of pgvector's functions.
pub(crate) fn supplies(name: &str) -> bool {
    signatures::known(name)
}

/// The elements of a vector of some kind, rounded to half precision when
/// read as a halfvec, which a vector past 65504 cannot be.
fn cells(v: &Value<'_>, half: bool) -> Result<Vec<f32>, EvalError> {
    Ok(match v {
        Value::HalfVector(h) => h.to_f32_vec(),
        Value::Vector(_) | Value::Sq8Vector(_) if half => {
            // out of range, refused where no literal was read
            let as_half = crate::eval::cast::vector::convert(v, 0, VecEncoding::F16);
            let as_half = as_half.expect("a vector").map_err(|e| match e {
                EvalError::TypeMismatch { detail } => error("22003", detail),
                e => e,
            });
            match as_half? {
                Value::HalfVector(h) => h.to_f32_vec(),
                _ => unreachable!("converted to a halfvec"),
            }
        }
        Value::Vector(a) => a.to_vec(),
        Value::Sq8Vector(q) => spg_storage::quantize::dequantize(q),
        _ => unreachable!("resolved as a vector"),
    })
}

fn vector_of(cells: Vec<f32>, half: bool) -> Value<'static> {
    if half {
        Value::HalfVector(HalfVector::from_f32_slice(&cells))
    } else {
        Value::Vector(Cow::Owned(cells))
    }
}

/// Two vectors of one type, which must have one dimension count.
fn pair(l: &Value<'_>, r: &Value<'_>, half: bool) -> Result<(Vec<f32>, Vec<f32>), EvalError> {
    let (a, b) = (cells(l, half)?, cells(r, half)?);
    if a.len() != b.len() {
        let message = alloc::format!(
            "different {} dimensions {} and {}",
            type_name(half),
            a.len(),
            b.len()
        );
        return Err(error("22000", message));
    }
    Ok((a, b))
}

/// The distance named `how` between `a` and `b`.
fn measure(how: &str, a: &[f32], b: &[f32], layout: Layout) -> f64 {
    match how {
        "l2_distance" => libm::sqrt(f64::from(layout.l2_squared(a, b))),
        "l2_squared_distance" => f64::from(layout.l2_squared(a, b)),
        "inner_product" => f64::from(layout.dot(a, b)),
        "negative_inner_product" => -f64::from(layout.dot(a, b)),
        "cosine_distance" => layout.cosine(a, b),
        "l1_distance" => f64::from(layout.l1(a, b)),
        _ => libm::acos(f64::from(layout.dot(a, b)).clamp(-1.0, 1.0)) / core::f64::consts::PI,
    }
}

/// A bit string's length and bytes.
fn bits<'a>(v: &'a Value<'_>) -> (u32, &'a [u8]) {
    match v {
        Value::BitString { nbits, bytes } => (*nbits, bytes),
        _ => unreachable!("resolved as bits"),
    }
}

/// Hamming or Jaccard distance between two bit strings of one length.
fn bit_distance(jaccard: bool, l: &Value<'_>, r: &Value<'_>) -> Result<Value<'static>, EvalError> {
    let ((n, a), (m, b)) = (bits(l), bits(r));
    if n != m {
        return Err(error(
            "22000",
            alloc::format!("different bit lengths {n} and {m}"),
        ));
    }
    let count = |f: fn(u8, u8) -> u8| {
        a.iter()
            .zip(b)
            .map(|(x, y)| f(*x, *y).count_ones())
            .sum::<u32>()
    };
    if !jaccard {
        return Ok(Value::Float(f64::from(count(|x, y| x ^ y))));
    }
    let both = count(|x, y| x & y);
    let either = count(|x, _| x) + count(|_, y| y) - both;
    Ok(Value::Float(if both == 0 {
        1.0
    } else {
        1.0 - f64::from(both) / f64::from(either)
    }))
}

/// `l op r` for one of pgvector's distance operators; `None` where the
/// operands are not its types. A vector beside a halfvec is read as one.
pub(crate) fn operator(
    op: &str,
    l: &Value<'_>,
    r: &Value<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    if matches!((l, r), (Value::BitString { .. }, Value::BitString { .. })) {
        let jaccard = match op {
            "<~>" => false,
            "<%>" => true,
            _ => return None,
        };
        return Some(bit_distance(jaccard, l, r));
    }
    let how = match op {
        "<->" => "l2_distance",
        "<#>" => "negative_inner_product",
        "<=>" => "cosine_distance",
        "<+>" => "l1_distance",
        _ => return None,
    };
    let half = |v: &Value<'_>| match v {
        Value::Vector(_) | Value::Sq8Vector(_) => Some(false),
        Value::HalfVector(_) => Some(true),
        _ => None,
    };
    let (lh, rh) = (half(l)?, half(r)?);
    let half = lh || rh;
    let layout = if half { Layout::Half } else { Layout::Vector };
    Some(pair(l, r, half).map(|(a, b)| Value::Float(measure(how, &a, &b, layout))))
}

/// `l op r` where one side is an untyped literal, read as the other
/// side's vector or bit type.
pub(crate) fn operator_beside(
    op: &str,
    (lhs, l): (&Expr, &Value<'static>),
    (rhs, r): (&Expr, &Value<'static>),
) -> Option<Result<Value<'static>, EvalError>> {
    let unknown = crate::eval::is_unknown_string_literal;
    let read = |s: &str, like: &Value<'_>| {
        let ty = crate::eval::binop::vectors::any_dimension(like.data_type()?);
        let typed = crate::conversions::coerce_value(Value::text(s), ty, "", 0);
        Some(typed.map_err(|e| match e {
            crate::EngineError::Eval(e) => e,
            e => EvalError::TypeMismatch {
                detail: alloc::format!("{e}"),
            },
        }))
    };
    let ours = |v: &Value<'_>| {
        matches!(
            v,
            Value::Vector(_) | Value::HalfVector(_) | Value::BitString { .. }
        )
    };
    let pair = match (l, r) {
        (Value::Text(s), r) if ours(r) && unknown(lhs) => read(s, r)?.map(|l| (l, r.clone())),
        (l, Value::Text(s)) if ours(l) && unknown(rhs) => read(s, l)?.map(|r| (l.clone(), r)),
        _ => return None,
    };
    match pair {
        Ok((l, r)) => operator(op, &l, &r),
        Err(e) => Some(Err(e)),
    }
}

/// PostgreSQL's refusal of a call no overload, or more than one, takes.
fn refused(why: &Refusal, name: &str, types: &[Option<DataType>]) -> EvalError {
    let shown: Vec<String> = types
        .iter()
        .map(|t| crate::conversions::pg_type_name_for_error_opt(*t))
        .collect();
    let shown = shown.join(", ");
    EvalError::TypeMismatch {
        detail: match why {
            Refusal::Missing => alloc::format!(
                "function {name}({shown}) does not exist{}",
                crate::eval::NO_FUNCTION_HINT
            ),
            Refusal::NotUnique => alloc::format!(
                "function {name}({shown}) is not unique\nHINT:  Could not choose a best \
                 candidate function. You might need to add explicit type casts."
            ),
        },
    }
}

/// One of pgvector's functions over `args`; `None` for a name it lacks
/// or arguments none of its overloads takes.
pub(crate) fn call(name: &str, args: &[Value<'_>]) -> Option<Result<Value<'static>, EvalError>> {
    if !signatures::known(name) {
        return None;
    }
    let types: Vec<Option<DataType>> = args.iter().map(Value::data_type).collect();
    // a NULL carries no type: a bare one was resolved before evaluation,
    // a typed one is taken to fit
    let resolved = signatures::resolve(name, &types);
    if resolved != Err(Refusal::Missing) && args.iter().any(Value::is_null) {
        return Some(Ok(Value::Null));
    }
    let params = match resolved {
        Ok((params, _)) => params,
        Err(Refusal::Missing) => return None,
        Err(why) => return Some(Err(refused(&why, name, &types))),
    };
    Some(evaluate(name, &params, args))
}

fn evaluate(name: &str, params: &[P], args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    let half = params.first() == Some(&P::Half);
    let layout = if half { Layout::Half } else { Layout::Vector };
    let int = |i: usize| match args[i] {
        Value::Int(n) => n,
        Value::SmallInt(n) => i32::from(n),
        _ => unreachable!("resolved as an integer"),
    };
    // a typmod of -1 declares no dimension count
    let dim = || u32::try_from(int(1)).unwrap_or(0);
    let stem = name
        .strip_prefix("vector_")
        .or_else(|| name.strip_prefix("halfvec_"))
        .unwrap_or(name);
    if stem.ends_with("_distance") || stem.ends_with("inner_product") {
        if params[0] == P::Bit {
            return bit_distance(stem == "jaccard_distance", &args[0], &args[1]);
        }
        let (a, b) = pair(&args[0], &args[1], half)?;
        return Ok(Value::Float(measure(stem, &a, &b, layout)));
    }
    Ok(match stem {
        "dims" => Value::Int(i32::try_from(cells(&args[0], half)?.len()).expect("at most 16000")),
        "norm" | "l2_norm" => Value::Float(layout.norm(&cells(&args[0], half)?)),
        "add" | "sub" | "mul" | "concat" => {
            let op = match stem {
                "add" => BinOp::Add,
                "sub" => BinOp::Sub,
                "mul" => BinOp::Mul,
                _ => BinOp::Concat,
            };
            let (l, r) = (cells(&args[0], half)?, cells(&args[1], half)?);
            let (l, r) = (vector_of(l, half), vector_of(r, half));
            crate::eval::binop::vectors::apply(op, &l, &r).expect("two of one type")?
        }
        "l2_normalize" => {
            let a = cells(&args[0], half)?;
            let norm = layout.norm(&a);
            #[allow(clippy::cast_possible_truncation)]
            let scaled = a.iter().map(|x| {
                if norm > 0.0 {
                    (f64::from(*x) / norm) as f32
                } else {
                    0.0
                }
            });
            vector_of(scaled.collect(), half)
        }
        "binary_quantize" => arrays::binary_quantize(&cells(&args[0], half)?),
        "subvector" => vector_of(
            arrays::subvector(&cells(&args[0], half)?, int(1), int(2), half)?,
            half,
        ),
        // its state is double precision[]; the name says which type it builds
        "avg" => arrays::average(&arrays::float8s(&args[0]), name)?,
        "array_to_vector" | "array_to_halfvec" => {
            let encoding = if stem == "array_to_vector" {
                VecEncoding::F32
            } else {
                VecEncoding::F16
            };
            arrays::from_array(&args[0], dim(), encoding).expect("resolved as an array")?
        }
        "to_float4" => Value::RealArray(cells(&args[0], half)?.into_iter().map(Some).collect()),
        // a dimension count checked, and the type the name says
        _ => {
            let to_half = stem == "to_halfvec" || (stem != "to_vector" && half);
            let encoding = if to_half {
                VecEncoding::F16
            } else {
                VecEncoding::F32
            };
            arrays::build(cells(&args[0], to_half)?, dim(), encoding)?
        }
    })
}

fn untyped(a: &Expr) -> bool {
    matches!(a, Expr::Literal(Literal::String(_) | Literal::Null))
}

/// A NULL, which as a value carries no type to choose an overload by.
fn null(a: &Expr) -> bool {
    match a {
        Expr::Cast { expr, .. } => null(expr),
        a => matches!(a, Expr::Literal(Literal::Null)),
    }
}

/// The arguments of a call to one of pgvector's functions with each
/// untyped literal, or bare NULL, cast to the type PostgreSQL reads it
/// as, or the refusal of the call; `None` without one, or a NULL, to
/// choose the overload by, and when there is nothing to cast.
fn typed_call(
    name: &str,
    args: &[Expr],
    cols: &[ColumnSchema],
) -> Option<Result<Vec<Expr>, EvalError>> {
    if !signatures::known(name) || !args.iter().any(|a| untyped(a) || null(a)) {
        return None;
    }
    let types: Vec<Option<DataType>> = args
        .iter()
        .map(|a| {
            if untyped(a) {
                None
            } else {
                crate::describe::describe_expr_type(a, cols)
            }
        })
        .collect();
    let params = match signatures::resolve(name, &types) {
        Ok(_) if !args.iter().any(untyped) => return None,
        Ok((params, _)) => params,
        Err(why) => return Some(Err(refused(&why, name, &types))),
    };
    let typed = args.iter().zip(params).map(|(a, p)| {
        if !untyped(a) {
            return a.clone();
        }
        Expr::Cast {
            expr: Box::new(a.clone()),
            target: CastTarget::Named(String::from(signatures::written(p))),
        }
    });
    Some(Ok(typed.collect()))
}

/// A call to one of pgvector's functions with an untyped literal, run by
/// `eval` with each such argument cast as [`typed_call`] casts it. Out of
/// line: the evaluator's frame bounds expression depth.
#[inline(never)]
pub(crate) fn untyped_call(
    name: &str,
    args: &[Expr],
    ctx: &crate::eval::EvalContext<'_>,
    eval: impl FnOnce(&[Expr]) -> Result<Value<'static>, EvalError>,
) -> Option<Result<Value<'static>, EvalError>> {
    Some(typed_call(name, args, ctx.columns)?.and_then(|typed| eval(&typed)))
}

/// The type a call to one of pgvector's functions answers.
pub(crate) fn result_type(name: &str, args: &[Expr], cols: &[ColumnSchema]) -> Option<DataType> {
    if !signatures::known(name) {
        return None;
    }
    let types: Vec<Option<DataType>> = args
        .iter()
        .map(|a| {
            if untyped(a) {
                None
            } else {
                crate::describe::describe_expr_type(a, cols)
            }
        })
        .collect();
    let (_, r) = signatures::resolve(name, &types).ok()?;
    let vector = |encoding| DataType::Vector { dim: 0, encoding };
    Some(match r {
        R::Int => DataType::Int,
        R::Float => DataType::Float,
        R::Vector => vector(VecEncoding::F32),
        R::Half => vector(VecEncoding::F16),
        R::Bit => DataType::Bit(0),
        R::Reals => DataType::RealArray,
    })
}
