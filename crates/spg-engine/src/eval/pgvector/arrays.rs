//! pgvector's vectors built from and read as arrays, and the functions
//! that cut or summarise one: `array[1,2]::vector`, `v::real[]`,
//! `subvector`, `binary_quantize`, the average's final step.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::halfvec::HalfVector;
use spg_storage::{NumericCell, Value, VecEncoding};

use super::{error, type_name};
use crate::eval::EvalError;

const MAX_DIM: usize = 16000;

/// `cells` as a vector of `encoding`, refused as pgvector refuses one
/// built element by element: a dimension count outside 1..16000, or not
/// the `dim` declared, NaN, an infinity, a halfvec element past 65504.
pub(super) fn build(
    cells: Vec<f32>,
    dim: u32,
    encoding: VecEncoding,
) -> Result<Value<'static>, EvalError> {
    let half = encoding == VecEncoding::F16;
    let ty = type_name(half);
    if cells.is_empty() {
        return Err(error(
            "22000",
            alloc::format!("{ty} must have at least 1 dimension"),
        ));
    }
    if cells.len() > MAX_DIM {
        let message = alloc::format!("{ty} cannot have more than {MAX_DIM} dimensions");
        return Err(error("54000", message));
    }
    if dim != 0 && cells.len() != dim as usize {
        let message = alloc::format!("expected {dim} dimensions, not {}", cells.len());
        return Err(error("22000", message));
    }
    for x in &cells {
        if x.is_nan() {
            return Err(error("22000", alloc::format!("NaN not allowed in {ty}")));
        }
        if x.is_infinite() {
            return Err(error(
                "22000",
                alloc::format!("infinite value not allowed in {ty}"),
            ));
        }
        if half && crate::eval::binop::vectors::to_half(*x).is_infinite() {
            let shown = crate::eval::format::format_real(*x);
            let message = alloc::format!("\"{shown}\" is out of range for type halfvec");
            return Err(error("22003", message));
        }
    }
    Ok(match encoding {
        VecEncoding::F32 => Value::Vector(Cow::Owned(cells)),
        VecEncoding::F16 => Value::HalfVector(HalfVector::from_f32_slice(&cells)),
        VecEncoding::Sq8 => Value::Sq8Vector(spg_storage::quantize::quantize(&cells)),
    })
}

/// An integer, real, double precision or numeric array as a vector of
/// `encoding`; `None` for any other value.
pub(crate) fn from_array(
    v: &Value<'_>,
    dim: u32,
    encoding: VecEncoding,
) -> Option<Result<Value<'static>, EvalError>> {
    fn whole<T>(
        items: &[Option<T>],
        f: impl Fn(&T) -> Result<f32, EvalError>,
    ) -> Result<Vec<f32>, EvalError> {
        if items.iter().any(Option::is_none) {
            return Err(error("22004", String::from("array must not contain nulls")));
        }
        items.iter().flatten().map(f).collect()
    }
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let cells = match v {
        Value::IntArray(xs) => whole(xs, |x| Ok(*x as f32)),
        Value::RealArray(xs) => whole(xs, |x| Ok(*x)),
        Value::FloatArray(xs) => whole(xs, |x| Ok(*x as f32)),
        Value::NumericArray(xs) => whole(xs, real_of_numeric),
        Value::IntArray2D(_) => Err(error("22000", String::from("array must be 1-D"))),
        _ => return None,
    };
    Some(cells.and_then(|cells| build(cells, dim, encoding)))
}

/// A numeric read as `real`, through its text as PostgreSQL reads it.
pub(crate) fn real_of_numeric(cell: &NumericCell) -> Result<f32, EvalError> {
    let text = crate::eval::value_to_text(&cell.to_value());
    let x: f32 = text.parse().expect("a numeric's text reads as a real");
    let finite = matches!(cell, NumericCell::Finite { .. } | NumericCell::Big(_));
    let zero = matches!(cell, NumericCell::Finite { scaled: 0, .. });
    if finite && (x.is_infinite() || (x == 0.0 && !zero)) {
        let message = alloc::format!("\"{text}\" is out of range for type real");
        return Err(error("22003", message));
    }
    Ok(x)
}

/// Elements `start` to `start + count - 1`, counted from 1 and clipped to
/// the vector, which must keep one.
pub(super) fn subvector(
    cells: &[f32],
    start: i32,
    count: i32,
    half: bool,
) -> Result<Vec<f32>, EvalError> {
    let end = start.saturating_add(count);
    let from = usize::try_from(start.max(1) - 1).unwrap_or(0);
    let to = usize::try_from(end - 1).unwrap_or(0).min(cells.len());
    if to <= from {
        let message = alloc::format!("{} must have at least 1 dimension", type_name(half));
        return Err(error("22000", message));
    }
    Ok(cells[from..to].to_vec())
}

/// One bit per element, set where the element is positive.
pub(super) fn binary_quantize(cells: &[f32]) -> Value<'static> {
    let mut bytes = alloc::vec![0u8; cells.len().div_ceil(8)];
    for (i, x) in cells.iter().enumerate() {
        if *x > 0.0 {
            bytes[i / 8] |= 0x80 >> (i % 8);
        }
    }
    Value::BitString {
        nbits: u32::try_from(cells.len()).expect("at most 16000 elements"),
        bytes: Cow::Owned(bytes),
    }
}

/// An array read as double precision, as the average's state is.
pub(super) fn float8s(v: &Value<'_>) -> Vec<Option<f64>> {
    let numeric = |cell: &NumericCell| {
        let text = crate::eval::value_to_text(&cell.to_value());
        text.parse().expect("a numeric's text reads as a double")
    };
    match v {
        Value::FloatArray(xs) => xs.clone(),
        Value::IntArray(xs) => xs.iter().map(|x| x.map(f64::from)).collect(),
        Value::SmallIntArray(xs) => xs.iter().map(|x| x.map(f64::from)).collect(),
        #[allow(clippy::cast_precision_loss)]
        Value::BigIntArray(xs) => xs.iter().map(|x| x.map(|x| x as f64)).collect(),
        Value::RealArray(xs) => xs.iter().map(|x| x.map(f64::from)).collect(),
        Value::NumericArray(xs) => xs.iter().map(|x| x.as_ref().map(numeric)).collect(),
        _ => unreachable!("resolved as double precision[]"),
    }
}

/// The final step of the average `name` over its state, the count and
/// then each element's sum; no rows averaged is NULL.
pub(super) fn average(state: &[Option<f64>], name: &str) -> Result<Value<'static>, EvalError> {
    let state: Vec<f64> = state.iter().map(|x| x.unwrap_or(0.0)).collect();
    let Some((&n, sums)) = state.split_first() else {
        return Err(error(
            "XX000",
            alloc::format!("{name}: expected state array"),
        ));
    };
    if n == 0.0 {
        return Ok(Value::Null);
    }
    #[allow(clippy::cast_possible_truncation)]
    let cells = sums.iter().map(|s| (s / n) as f32).collect();
    let encoding = if name.starts_with("halfvec") {
        VecEncoding::F16
    } else {
        VecEncoding::F32
    };
    build(cells, 0, encoding)
}
