//! A time or timestamp rounded to a column's or cast's fractional-second precision.

use spg_storage::Value;

use crate::eval::EvalError;

/// Round a TIME / TIMESTAMP value's microsecond field to `prec` fractional-
/// second digits (`prec` 0..=6), half away from zero, as PG's AdjustTimestamp
/// and MySQL 9.7 both do (`CAST('10:00:00.5' AS TIME)` is 10:00:01). A
/// timestamp rounded past the last one SPG holds is `timestamp out of range`
/// (matches PG18 behavior at its own end); a statement a release before 9.2.0
/// logged replays to the i64 its arithmetic wrapped to.
pub(crate) fn round_temporal_to_precision(
    v: Value<'static>,
    prec: u8,
) -> Result<Value<'static>, EvalError> {
    if prec >= 6 {
        return Ok(v);
    }
    let scale = 10i64.pow(u32::from(6 - prec));
    let older = crate::replay_mode::older_release();
    let reduce = |micros: i64| -> i128 {
        let (m, scale) = (i128::from(micros), i128::from(scale));
        let half = scale / 2;
        if m >= 0 {
            ((m + half) / scale) * scale
        } else {
            -(((-m + half) / scale) * scale)
        }
    };
    let instant = |micros: i64| -> Result<i64, EvalError> {
        if matches!(micros, i64::MIN | i64::MAX) {
            return Ok(micros);
        }
        if older {
            let half = scale / 2;
            return Ok(if micros >= 0 {
                (micros.wrapping_add(half) / scale) * scale
            } else {
                -((micros.wrapping_neg().wrapping_add(half) / scale) * scale)
            });
        }
        crate::eval::zone_wall::finite_instant(reduce(micros)).ok_or_else(|| {
            EvalError::TypeMismatch {
                detail: "timestamp out of range".into(),
            }
        })
    };
    // a time of day is under a day, far from the i64's ends
    let clock = |micros: i64| -> Result<i64, EvalError> { Ok(reduce(micros) as i64) };
    Ok(match v {
        Value::Timestamp(m) => Value::Timestamp(instant(m)?),
        Value::Timestamptz(m) if !older => Value::Timestamptz(instant(m)?),
        Value::Time(m) => Value::Time(clock(m)?),
        Value::TimeTz { us, offset_secs } => Value::TimeTz {
            us: clock(us)?,
            offset_secs,
        },
        other if !older => crate::eval::datetime_array::round_elements(other, instant, clock)?,
        other => other,
    })
}

/// A MySQL DATETIME or TIME cast rounded to `prec` places: rounding past the last timestamp SPG
/// holds is NULL with MySQL's warning 1441, as MySQL answers a DATETIME rounded past its range.
pub(crate) fn mysql_rounded(v: Value<'static>, prec: u8) -> Value<'static> {
    round_temporal_to_precision(v, prec).unwrap_or_else(|_| {
        crate::mysql_truncation::note_warning(1441, "Datetime function: datetime field overflow");
        Value::Null
    })
}
