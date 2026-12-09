//! A timestamp moved by an interval's months, days and microseconds, worked on an i128 wall
//! clock so a step near either end of the range is checked rather than overflowed.

use super::{DAY, TS_MIN, ZoneInstant, finite_instant};
use crate::eval::{EvalContext, EvalError};

/// 294277-01-01 00:00, where PG's range ends: a step may pass SPG's own last instant on the way
/// to a result in range, as PG's does.
const PG_END: i128 = 106_762_940 * DAY as i128;

fn out_of_range() -> EvalError {
    EvalError::TypeMismatch {
        detail: "timestamp out of range".into(),
    }
}

/// `wall` moved by `months` on the calendar, the day clamped to the new month's length; `None`
/// past any year a timestamp holds.
fn add_months(wall: i128, months: i64) -> Option<i128> {
    if months == 0 {
        return Some(wall);
    }
    let day = i32::try_from(wall.div_euclid(i128::from(DAY))).ok()?;
    let clock = wall.rem_euclid(i128::from(DAY));
    let (y, m, d) = crate::eval::civil_from_days(day);
    let total = i64::from(y) * 12 + i64::from(m) - 1;
    let total = total.checked_add(months)?;
    if !(-4713 * 12..=294_277 * 12).contains(&total) {
        return None;
    }
    let delta = i32::try_from(total - (i64::from(y) * 12 + i64::from(m) - 1)).ok()?;
    let (ny, nm, nd) = crate::eval::add_months_to_civil(y, m, d, delta);
    Some(super::day_wall(crate::eval::days_from_civil(ny, nm, nd)) + clock)
}

/// The wall clock in PG's range, else `timestamp out of range`.
fn in_pg_range(wall: Option<i128>) -> Result<i128, EvalError> {
    wall.filter(|w| (i128::from(TS_MIN)..PG_END).contains(w))
        .ok_or_else(out_of_range)
}

/// A timestamp stepped as PG's `timestamp_pl_interval` steps it: months on the calendar, then
/// days, then the microseconds, each step's result checked against the range, the last against
/// SPG's own.
pub(crate) fn step_timestamp(
    t: i64,
    months: i64,
    days: i64,
    micros: i64,
) -> Result<i64, EvalError> {
    let wall = in_pg_range(add_months(i128::from(t), months))?;
    let wall = in_pg_range(Some(wall + i128::from(days) * i128::from(DAY)))?;
    finite_instant(wall + i128::from(micros)).ok_or_else(out_of_range)
}

/// An instant stepped by an interval the way PostgreSQL steps a timestamptz: the calendar part
/// on the session zone's wall clock, then the time part as an absolute duration. The wall clock
/// may lie past an i64 while the instant is in range (`'294247-01-09 03:00:54.775806+00' +
/// '1 day'` in Tokyo).
pub(crate) fn step_in_zone(
    ts: i64,
    (months, days, micros): (i64, i64, i64),
    ctx: &EvalContext<'_>,
) -> Result<i64, EvalError> {
    let off = i128::from(ctx.session_tz_offset_at(ts));
    let local = add_months(i128::from(ts) + off, months).ok_or_else(out_of_range)?;
    let local = local + i128::from(days) * i128::from(DAY);
    let back = match ctx.session_zone().map(|z| ctx.zone_wall_to_utc(z, local)) {
        Some(ZoneInstant::At(t)) => i128::from(t),
        Some(ZoneInstant::OutOfRange) => return Err(out_of_range()),
        None | Some(ZoneInstant::UnknownZone) => local - off,
    };
    finite_instant(back + i128::from(micros)).ok_or_else(out_of_range)
}
