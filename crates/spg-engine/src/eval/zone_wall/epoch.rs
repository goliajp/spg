//! `to_timestamp(double precision)`: seconds from 1970 as an instant.

use spg_storage::{NumericKind, Value};

use super::{TS_MIN, finite_instant};
use crate::eval::EvalError;

/// 4714-11-24 BC and 294277-01-01 in seconds from 1970, the bounds PG checks the double against.
const FIRST_SECOND: f64 = -210_866_803_200.0;
const END_SECOND: f64 = 9_224_318_016_000.0;

/// The instant `arg` seconds from 1970 name, the argument read as a double first as PG's only
/// `to_timestamp(double precision)` does: infinite is infinity, NaN and a second outside the range
/// are refused with the double in `%g` (matches PG18 behavior), the range ending for SPG at its
/// last microsecond. A statement a release before 9.2.0 logged replays to what it stored.
pub(crate) fn epoch_instant(arg: &Value<'_>) -> Result<Value<'static>, EvalError> {
    if crate::replay_mode::older_release() {
        return older(arg);
    }
    let secs = match arg {
        Value::Null => return Ok(Value::Null),
        Value::Int(n) => f64::from(*n),
        Value::SmallInt(n) => f64::from(*n),
        Value::BigInt(n) => *n as f64,
        Value::Float(f) => *f,
        Value::Real(f) => f64::from(*f),
        Value::Numeric { kind, .. } if *kind == NumericKind::NaN => f64::NAN,
        Value::Numeric { kind, .. } if *kind == NumericKind::PosInf => f64::INFINITY,
        Value::Numeric { kind, .. } if *kind == NumericKind::NegInf => f64::NEG_INFINITY,
        // the decimal's nearest double, as numeric_float8 reads its text
        Value::Numeric { scaled, scale, .. } => alloc::format!("{scaled}e-{scale}")
            .parse::<f64>()
            .unwrap_or(f64::NAN),
        other => return Err(not_a_number(other)),
    };
    if secs.is_nan() {
        return Err(super::out_of_range("timestamp cannot be NaN".into()));
    }
    if secs.is_infinite() {
        return Ok(Value::Timestamp(if secs > 0.0 {
            i64::MAX
        } else {
            i64::MIN
        }));
    }
    let out_of_range = || EvalError::TypeMismatch {
        detail: alloc::format!("timestamp out of range: \"{}\"", super::made::float_g(secs)),
    };
    if !(FIRST_SECOND..END_SECOND).contains(&secs) {
        return Err(out_of_range());
    }
    // PG moves the double to its 2000 epoch before rounding to the microsecond
    const EPOCH_2000: f64 = 946_684_800.0;
    let micros = ((secs - EPOCH_2000) * 1_000_000.0).round_ties_even() as i64;
    let unix = i128::from(micros) + i128::from(EPOCH_2000 as i64) * 1_000_000;
    match finite_instant(unix) {
        Some(t) if t >= TS_MIN => Ok(Value::Timestamp(t)),
        _ => Err(out_of_range()),
    }
}

fn not_a_number(v: &Value<'_>) -> EvalError {
    EvalError::TypeMismatch {
        detail: alloc::format!(
            "to_timestamp(): needs numeric epoch, got {}",
            crate::conversions::pg_type_name_for_error_opt(v.data_type())
        ),
    }
}

/// What a release before 9.2.0 made of the seconds.
fn older(arg: &Value<'_>) -> Result<Value<'static>, EvalError> {
    match arg {
        Value::Null => Ok(Value::Null),
        Value::Int(n) => Ok(Value::Timestamp(i64::from(*n).saturating_mul(1_000_000))),
        Value::BigInt(n) => Ok(Value::Timestamp(n.saturating_mul(1_000_000))),
        Value::SmallInt(n) => Ok(Value::Timestamp(i64::from(*n).saturating_mul(1_000_000))),
        Value::Float(f) => Ok(Value::Timestamp((*f * 1_000_000.0).round() as i64)),
        Value::Numeric { scaled, scale, .. } => {
            let ten_pow = 10i128.pow(u32::from(*scale));
            let us = i64::try_from(*scaled * 1_000_000 / ten_pow).unwrap_or(i64::MAX);
            Ok(Value::Timestamp(us))
        }
        other => Err(not_a_number(other)),
    }
}

/// A timestamp's Julian day: the day number plus its fraction as numeric division gives it,
/// rounded and at that division's scale (matches PG18 behavior); a statement a release before
/// 9.2.0 logged cut the fraction at scale 20.
pub(crate) fn julian(days: i32, day_micros: i64) -> Value<'static> {
    let jd = i128::from(days) + 2_440_588;
    let (frac, scale) = if crate::replay_mode::older_release() {
        (
            i128::from(day_micros) * 10_i128.pow(20) / 86_400_000_000,
            20,
        )
    } else {
        crate::numeric::numeric_div(i128::from(day_micros), 0, 86_400_000_000, 0)
            .expect("a day's micros divide in range")
    };
    Value::Numeric {
        scaled: jd * 10_i128.pow(u32::from(scale)) + frac,
        scale,
        kind: NumericKind::Finite,
    }
}
