//! MySQL's time functions' arguments and results: SEC_TO_TIME, MAKETIME,
//! ADDTIME, SUBTIME and TIMEDIFF read text and numbers as MySQL does and
//! hold what they compute to TIME's range, with MySQL's warnings.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

use crate::mysql_time::{LIMIT, Read, SECOND, micros, read};

/// A function's TIME argument as MySQL reads it: text, or a number as
/// hhmmss. What is no time is NULL with warning 1292, worded as a datetime
/// for the first argument of ADDTIME, SUBTIME and TIMEDIFF, which may be
/// one.
pub(crate) fn argument(
    v: &Value<'_>,
    datetime: bool,
    name: &str,
) -> Result<Option<i64>, crate::eval::EvalError> {
    let (read, shown) = match v {
        Value::Null => return Ok(None),
        Value::Time(us) | Value::TimeTz { us, .. } => return Ok(Some(*us)),
        Value::Timestamp(us) => return Ok(Some(us.rem_euclid(24 * 3600 * SECOND))),
        Value::ZeroDate | Value::ZeroTimestamp => return Ok(Some(0)),
        v => read(v).ok_or_else(|| crate::eval::EvalError::TypeMismatch {
            detail: alloc::format!(
                "{name}: needs time, got {}",
                crate::conversions::pg_type_name_for_error_opt(v.data_type())
            ),
        })?,
    };
    let warn = || {
        let message = if datetime {
            alloc::format!("Incorrect datetime value: '{shown}'")
        } else {
            alloc::format!("Truncated incorrect time value: '{shown}'")
        };
        crate::mysql_truncation::note_warning(1292, &message);
    };
    Ok(match read {
        Read::Exact(us) | Read::Clamped(us) => Some(us),
        Read::Trailing(us) => {
            warn();
            Some(us)
        }
        Read::Beyond(_) | Read::BadField | Read::Junk => {
            warn();
            None
        }
    })
}

/// A number of seconds (or hours, minutes) in microseconds, the seventh
/// fractional digit rounding; text is read as MySQL reads a number.
pub(crate) fn micros_of(v: &Value<'_>) -> Option<i64> {
    match v {
        Value::SmallInt(n) => Some(i64::from(*n) * SECOND),
        Value::Int(n) => Some(i64::from(*n) * SECOND),
        Value::BigInt(n) => Some(n.saturating_mul(SECOND)),
        Value::Numeric { .. } | Value::Float(_) | Value::Real(_) => {
            decimal_micros(&crate::eval::value_to_text(v))
        }
        // read as a DECIMAL, and warned of under that name
        Value::Text(s) => match crate::eval::mysql_numbers::mysql_cast_text(s, true) {
            Value::Text(t) => decimal_micros(&t),
            _ => None,
        },
        _ => None,
    }
}

fn decimal_micros(shown: &str) -> Option<i64> {
    let digits = shown.trim_start_matches(['-', '+']);
    let (w, f) = digits.split_once('.').unwrap_or((digits, ""));
    let w = if w.is_empty() { "0" } else { w };
    let us = w.parse::<i64>().ok()?.saturating_mul(SECOND) + micros(f);
    Some(if shown.starts_with('-') { -us } else { us })
}

/// A TIME a function computed, held to the range. Past it MySQL warns 1292,
/// naming the input (`SEC_TO_TIME(4000000)`) or else the computed time
/// (`MAKETIME(900, 0, 0)`, `TIMEDIFF`).
pub(crate) fn computed(us: i64, input: Option<&str>) -> i64 {
    if us.abs() <= LIMIT {
        return us;
    }
    let shown = input.map_or_else(|| crate::eval::format_time(us), String::from);
    crate::mysql_truncation::note_warning(
        1292,
        &alloc::format!("Truncated incorrect time value: '{shown}'"),
    );
    us.clamp(-LIMIT, LIMIT)
}

/// ADDTIME / SUBTIME past the range, which MySQL's warning 6527 names by
/// the call, its arguments written as literals.
pub(crate) fn summed(us: i64, name: &str, args: &[Value<'_>]) -> i64 {
    if us.abs() <= LIMIT {
        return us;
    }
    let written: Vec<String> = args
        .iter()
        .map(|a| match a {
            Value::Text(_)
            | Value::Time(_)
            | Value::Date(_)
            | Value::Timestamp(_)
            | Value::ZeroDate
            | Value::ZeroTimestamp => {
                alloc::format!("'{}'", crate::eval::value_to_text(a))
            }
            a => crate::eval::value_to_text(a),
        })
        .collect();
    let call = alloc::format!("{name}({})", written.join(","));
    crate::mysql_truncation::note_warning(
        6527,
        &alloc::format!("TIME value is out of range in '{call}'"),
    );
    us.clamp(-LIMIT, LIMIT)
}
