//! pgvector 0.8's `sum` and `avg` over vectors, and over halfvecs alike,
//! measured on PG 18. `sum` adds element by element in single precision,
//! a step that overflows failing the query even when a later row would bring
//! the total back (`[3e38]`, `[3e38]`, `[-3e38]`); `avg` sums in double
//! precision (`avg` of `[3e38]` twice is `[3e+38]`). Both answer the input's
//! type, and a halfvec's running sum is rounded to half precision each step.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_storage::Value;
use spg_storage::halfvec::HalfVector;

use crate::eval::EvalError;

#[derive(Debug, Clone)]
pub(super) struct VecSum {
    single: Vec<f32>,
    double: Vec<f64>,
    overflowed: bool,
    half: bool,
}

/// `v` added to the running sums, or `None` when `v` is no vector.
pub(super) fn add(slot: &mut Option<Box<VecSum>>, v: &Value<'_>) -> Option<Result<(), EvalError>> {
    let (cells, half) = match v {
        Value::Vector(a) => (a.to_vec(), false),
        Value::HalfVector(h) => (h.to_f32_vec(), true),
        _ => return None,
    };
    let b = VecSum {
        double: cells.iter().map(|c| f64::from(*c)).collect(),
        single: cells,
        overflowed: false,
        half,
    };
    Some(merge(slot, Some(Box::new(b))))
}

/// A parallel shard's running sums folded into `slot`.
pub(super) fn merge(
    slot: &mut Option<Box<VecSum>>,
    b: Option<Box<VecSum>>,
) -> Result<(), EvalError> {
    let Some(b) = b else { return Ok(()) };
    let Some(a) = slot else {
        *slot = Some(b);
        return Ok(());
    };
    if a.single.len() != b.single.len() {
        return Err(EvalError::Raised {
            sqlstate: Cow::Borrowed("22000"),
            message: alloc::format!(
                "different {} dimensions {} and {}",
                if a.half { "halfvec" } else { "vector" },
                a.single.len(),
                b.single.len()
            ),
        });
    }
    for (s, c) in a.single.iter_mut().zip(&b.single) {
        *s = if a.half {
            crate::eval::binop::vectors::to_half(*s + c)
        } else {
            *s + c
        };
        a.overflowed |= s.is_infinite();
    }
    for (s, c) in a.double.iter_mut().zip(&b.double) {
        *s += c;
    }
    a.overflowed |= b.overflowed;
    Ok(())
}

/// The sum, or the average over `count` rows.
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
pub(super) fn finish(sum: &VecSum, count: Option<i64>) -> Result<Value<'static>, EvalError> {
    let cells: Vec<f32> = match count {
        None if sum.overflowed => {
            return Err(EvalError::Raised {
                sqlstate: Cow::Borrowed("22003"),
                message: alloc::string::String::from("value out of range: overflow"),
            });
        }
        None => sum.single.clone(),
        Some(n) => sum.double.iter().map(|s| (s / n as f64) as f32).collect(),
    };
    Ok(if sum.half {
        Value::HalfVector(HalfVector::from_f32_slice(&cells))
    } else {
        Value::Vector(Cow::Owned(cells))
    })
}
