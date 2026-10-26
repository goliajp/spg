//! pgvector's `vector` and `halfvec` as a cast or a column takes a value:
//! from their text, from each other, a `vector` past 65504 refused as no
//! `halfvec`, and a declared dimension count checked, in pgvector's words.

use alloc::borrow::Cow;
use alloc::vec::Vec;

use spg_storage::halfvec::HalfVector;
use spg_storage::{DataType, Value, VecEncoding};

use crate::eval::EvalError;

/// The type a cast's written target names: `vector(3)`, `halfvec`,
/// `halfvec(3)`, the parser having checked the dimension count.
pub(crate) fn named_target(name: &str) -> Option<DataType> {
    let (head, dim) = match name.split_once('(') {
        Some((head, rest)) => (head, rest.strip_suffix(')')?.parse().ok()?),
        None => (name, 0),
    };
    let encoding = match head {
        "vector" => VecEncoding::F32,
        "halfvec" => VecEncoding::F16,
        _ => return None,
    };
    Some(DataType::Vector { dim, encoding })
}

/// `v` as a vector of `encoding` and, unless 0, `dim` dimensions; `None`
/// where `v` is not a vector of some kind, text or a number array.
pub(crate) fn convert(
    v: &Value<'_>,
    dim: u32,
    encoding: VecEncoding,
) -> Option<Result<Value<'static>, EvalError>> {
    let half = encoding == VecEncoding::F16;
    let cells: Vec<f32> = match v {
        Value::Vector(a) => a.to_vec(),
        Value::HalfVector(h) => h.to_f32_vec(),
        Value::Sq8Vector(q) => spg_storage::quantize::dequantize(q),
        Value::Text(s) => match crate::eval::vector_text::read_vector(s, half) {
            Ok(cells) => cells,
            Err(e) => return Some(Err(e)),
        },
        _ => return crate::eval::pgvector::from_array(v, dim, encoding),
    };
    Some(build(cells, dim, encoding))
}

fn build(cells: Vec<f32>, dim: u32, encoding: VecEncoding) -> Result<Value<'static>, EvalError> {
    if encoding == VecEncoding::F16
        && let Some(x) = cells
            .iter()
            .find(|x| crate::eval::binop::vectors::to_half(**x).is_infinite())
    {
        let shown = crate::eval::format::format_real(*x);
        return Err(EvalError::TypeMismatch {
            detail: alloc::format!("\"{shown}\" is out of range for type halfvec"),
        });
    }
    if dim != 0 && cells.len() != dim as usize {
        return Err(EvalError::TypeMismatch {
            detail: alloc::format!("expected {dim} dimensions, not {}", cells.len()),
        });
    }
    Ok(match encoding {
        VecEncoding::F32 => Value::Vector(Cow::Owned(cells)),
        VecEncoding::F16 => Value::HalfVector(HalfVector::from_f32_slice(&cells)),
        VecEncoding::Sq8 => Value::Sq8Vector(spg_storage::quantize::quantize(&cells)),
    })
}
