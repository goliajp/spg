//! A timestamptz cast down to the wall clock of the session zone.

use spg_storage::Value;

use super::{DAY, in_range, instant};
use crate::eval::EvalError;

/// A timestamptz `t` cast down to a date, a timestamp or (`to_time`) a time, read on the
/// session zone's clock `off` micros east of UTC; an infinity stays one. A statement a release
/// before 9.2.0 logged replays to what it stored: the reading saturating at the i64's ends,
/// a date past its range kept as the timestamp.
pub(crate) fn cast_wall(
    t: i64,
    off: i64,
    target: &spg_sql::ast::CastTarget,
    clock: Option<spg_storage::DataType>,
) -> Result<Value<'static>, EvalError> {
    use spg_sql::ast::CastTarget;
    let to_time = clock == Some(spg_storage::DataType::Time);
    if clock == Some(spg_storage::DataType::TimeTz) {
        if t == i64::MAX || t == i64::MIN {
            return Ok(Value::Null);
        }
        let local = i128::from(t) + i128::from(off);
        return Ok(Value::TimeTz {
            us: local.rem_euclid(i128::from(DAY)) as i64,
            offset_secs: (off / 1_000_000) as i32,
        });
    }
    if crate::replay_mode::older_release() {
        let local = t.saturating_add(off);
        return Ok(match target {
            CastTarget::Date => {
                i32::try_from(local.div_euclid(DAY)).map_or(Value::Timestamp(local), Value::Date)
            }
            _ if to_time => Value::Time(local.rem_euclid(DAY)),
            _ => Value::Timestamp(local),
        });
    }
    let infinite = t == i64::MAX || t == i64::MIN;
    let local = if infinite {
        i128::from(t)
    } else {
        i128::from(t) + i128::from(off)
    };
    Ok(match target {
        CastTarget::Date if infinite => {
            Value::Date(if t == i64::MAX { i32::MAX } else { i32::MIN })
        }
        CastTarget::Date => Value::Date(local.div_euclid(i128::from(DAY)) as i32),
        _ if to_time => Value::Time(local.rem_euclid(i128::from(DAY)) as i64),
        _ if infinite => Value::Timestamp(t),
        _ => Value::Timestamp(in_range(instant(local))?),
    })
}

/// The clock type a cast reads a timestamptz's local time of day into: time, or a timetz at the
/// session offset (matches PG18 behavior; a statement a release before 9.2.0 logged read a
/// timetz at UTC).
pub(crate) fn clock_target(named: Option<spg_storage::DataType>) -> Option<spg_storage::DataType> {
    use spg_storage::DataType::{Time, TimeTz};
    match named {
        Some(Time) => named,
        Some(TimeTz) if !crate::replay_mode::older_release() => named,
        _ => None,
    }
}
