//! A date moved by days, set at a time of day, or compared with a timestamp, each checked
//! against the range the result is held in.

use spg_storage::Value;

use super::super::zone_wall::{date_midnight, day_wall, finite_instant, out_of_range};
use crate::eval::EvalError;

/// 4714-11-24 BC and 5874897-12-31 as days from 1970, the first and last day a date holds.
const DATE_FIRST: i64 = -2_440_588;
const DATE_LAST: i64 = 2_145_042_905;

/// A date against a timestamp, both on one line.
pub(super) fn date_vs_ts(d: i32, t: i64) -> core::cmp::Ordering {
    date_on_timeline(d).cmp(&ts_on_timeline(t))
}

/// A timestamp on one line with dates: its infinities beyond every day.
fn ts_on_timeline(t: i64) -> i128 {
    match t {
        i64::MAX => i128::MAX,
        i64::MIN => i128::MIN,
        _ => i128::from(t),
    }
}

/// A date's midnight on that line: a day past the timestamp range still sorts after every
/// finite timestamp and before infinity (matches PG18 behavior). A statement a release before
/// 9.2.0 logged compares as its wrapped multiply did.
fn date_on_timeline(d: i32) -> i128 {
    if crate::replay_mode::older_release() {
        return i128::from(i64::from(d).wrapping_mul(86_400_000_000));
    }
    match d {
        i32::MAX => i128::MAX,
        i32::MIN => i128::MIN,
        _ => day_wall(d),
    }
}

/// `date + n` (`n` negated for `date - n`): an infinite date stays itself, and a day outside
/// the date's range is PG's `date out of range`; `what` names the operation for a statement a
/// release before 9.2.0 logged, which took any day an i32 holds.
pub(super) fn date_plus_days(d: i32, n: i64, what: &str) -> Result<Value<'static>, EvalError> {
    if d == i32::MAX || d == i32::MIN {
        return Ok(Value::Date(d));
    }
    let days = i64::from(d).saturating_add(n);
    if crate::replay_mode::older_release() {
        return i32::try_from(days)
            .map(Value::Date)
            .map_err(|_| EvalError::TypeMismatch {
                detail: alloc::format!("{what} overflows DATE range"),
            });
    }
    if (DATE_FIRST..=DATE_LAST).contains(&days) {
        Ok(Value::Date(days as i32))
    } else {
        Err(out_of_range("date out of range".into()))
    }
}

/// `date + time`: the date's midnight, then the time added, as PG's `datetime_timestamp`
/// does; an infinite date stays infinite.
pub(super) fn date_at_time(d: i32, t: i64) -> Result<Value<'static>, EvalError> {
    if crate::replay_mode::older_release() {
        let micros = crate::eval::fraction_seconds::wall_micros(d, t);
        return micros
            .map(Value::Timestamp)
            .ok_or_else(super::ts_out_of_range);
    }
    let midnight = date_midnight(d)?;
    if midnight == i64::MAX || midnight == i64::MIN {
        return Ok(Value::Timestamp(midnight));
    }
    finite_instant(i128::from(midnight) + i128::from(t))
        .map(Value::Timestamp)
        .ok_or_else(super::ts_out_of_range)
}

/// `date + timetz`: the instant of that wall clock at the time's offset `east` seconds east of
/// UTC, PG's `date out of range for timestamp` when it falls outside the range (matches PG18
/// behavior: `date '294247-01-10' + timetz '05:00:54.775806+01'` is in range).
pub(super) fn date_at_timetz(d: i32, us: i64, east: i32) -> Result<Value<'static>, EvalError> {
    let zone = i64::from(east) * 1_000_000;
    if crate::replay_mode::older_release() {
        let micros = crate::eval::fraction_seconds::instant_micros(d, us, Some(zone));
        return micros
            .map(Value::Timestamp)
            .ok_or_else(super::ts_out_of_range);
    }
    if d == i32::MAX || d == i32::MIN {
        return Ok(Value::Timestamp(if d == i32::MAX {
            i64::MAX
        } else {
            i64::MIN
        }));
    }
    // past PostgreSQL's range the date is out of range; short of it, past SPG's, the timestamp
    let at = day_wall(d) + i128::from(us) - i128::from(zone);
    if !(i128::from(crate::eval::zone_wall::TS_MIN)..106_762_940 * 86_400_000_000).contains(&at) {
        return Err(EvalError::TypeMismatch {
            detail: "date out of range for timestamp".into(),
        });
    }
    finite_instant(at)
        .map(Value::Timestamp)
        .ok_or_else(super::ts_out_of_range)
}

/// Why `s` is no date, in the words of date input.
pub(super) fn input_error(s: &str) -> EvalError {
    crate::eval::cast::cast_value_ref_in(
        Value::text(alloc::string::String::from(s)),
        &spg_sql::ast::CastTarget::Date,
        false,
    )
    .err()
    .unwrap_or_else(|| EvalError::TypeMismatch {
        detail: alloc::format!("invalid input syntax for type date: \"{s}\""),
    })
}
