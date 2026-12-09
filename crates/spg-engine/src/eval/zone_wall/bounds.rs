//! Where a date or timestamp leaves the range PostgreSQL holds.

use spg_storage::Value;

use super::{DAY, TS_MIN, day_wall, finite_instant};
use crate::eval::EvalError;

/// A date's midnight as a timestamp, its infinities kept; a day past the last timestamp SPG
/// holds is PG's `date out of range for timestamp`. A statement a release before 9.2.0 logged
/// replays to the i64 its multiply wrapped to.
pub(crate) fn date_midnight(days: i32) -> Result<i64, EvalError> {
    match days {
        i32::MAX => Ok(i64::MAX),
        i32::MIN => Ok(i64::MIN),
        _ if crate::replay_mode::older_release() => Ok(i64::from(days).wrapping_mul(DAY)),
        _ => finite_instant(day_wall(days)).ok_or_else(|| EvalError::TypeMismatch {
            detail: "date out of range for timestamp".into(),
        }),
    }
}

/// `date_trunc`'s answer for a finite `t`: a boundary before the first instant is out of range
/// (matches PG18 behavior: `date_trunc('year', timestamp '4714-11-24 BC')`); a statement a
/// release before 9.2.0 logged kept it.
pub(crate) fn truncated(t: i64, out: i64) -> Result<Value<'static>, EvalError> {
    let finite = t != i64::MAX && t != i64::MIN;
    if finite && out < TS_MIN && !crate::replay_mode::older_release() {
        return Err(EvalError::TypeMismatch {
            detail: "timestamp out of range".into(),
        });
    }
    Ok(Value::Timestamp(out))
}

/// Whether the timestamp `t` read from `days` lies in range: the instant is bounded, not the day,
/// so a fraction may round onto the first instant from the day before and an offset east of UTC
/// takes the first day's first hours out (matches PG18 behavior: `'4714-11-24 00:00+01 BC'` is
/// out of range); a statement a release before 9.2.0 logged was bounded by the day.
pub(crate) fn read_in_range(days: i32, t: i64) -> bool {
    if crate::replay_mode::older_release() {
        return crate::eval::format::date_days_in_pg_range(days);
    }
    t >= TS_MIN
}

/// A date read as a timestamp at PG's end: a day from 294277 on is out of range (matches PG18
/// behavior); a statement a release before 9.2.0 logged took it.
pub(crate) fn timestamp_day(d: i32) -> Result<i32, EvalError> {
    if (106_762_940..i32::MAX).contains(&d) && !crate::replay_mode::older_release() {
        return Err(EvalError::TypeMismatch {
            detail: "date out of range for timestamp".into(),
        });
    }
    Ok(d)
}

/// A datetime value out of its range in PG's own words, SQLSTATE 22008.
pub(crate) fn out_of_range(message: alloc::string::String) -> EvalError {
    EvalError::Raised {
        sqlstate: "22008".into(),
        message,
    }
}
