//! A wall clock read in a zone as a UTC instant, checked against the timestamp range.

use spg_storage::Value;

use super::EvalError;

mod epoch;
mod made;
mod step;
mod wide;
pub(crate) use epoch::{epoch_instant, julian};
pub(crate) use made::{made_instant, make_date, make_wall, numeric_zone};
pub(crate) use step::{step_in_zone, step_timestamp};
pub(crate) use wide::{local_wall, restore_field, restore_wall};

const DAY: i64 = 86_400_000_000;

/// 400 gregorian years: a wall clock moved by whole cycles keeps its date and weekday, and a
/// zone's rules past its last transition repeat yearly, so the offset found there is the same.
const CYCLE: i128 = 146_097 * DAY as i128;

/// The first instant a timestamp holds, 4714-11-24 00:00 UTC BC (matches PG18).
pub(crate) const TS_MIN: i64 = -2_440_588 * DAY;

/// Above this a wall clock is read 400-year cycles earlier, so no zone lookup nears the i64 edge.
const PROBE_MAX: i64 = i64::MAX / 2;

/// What a zone makes of a wall clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZoneInstant {
    /// The UTC instant, a finite timestamp.
    At(i64),
    /// The instant falls outside the timestamp range.
    OutOfRange,
    /// The zone names nothing SPG knows.
    UnknownZone,
}

impl ZoneInstant {
    /// The instant, or `None` for both failures.
    pub(crate) const fn ok(self) -> Option<i64> {
        match self {
            Self::At(t) => Some(t),
            _ => None,
        }
    }
}

/// The finite timestamp `t` names, or `None` outside the range; a statement a release before
/// 9.2.0 logged replays to the i64 its own arithmetic wrapped to.
pub(crate) fn finite_instant(t: i128) -> Option<i64> {
    if crate::replay_mode::older_release() {
        return Some(t as i64);
    }
    (i128::from(TS_MIN)..i128::from(i64::MAX))
        .contains(&t)
        .then_some(t as i64)
}

pub(crate) fn instant(t: i128) -> ZoneInstant {
    finite_instant(t).map_or(ZoneInstant::OutOfRange, ZoneInstant::At)
}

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

/// The UTC instant a wall clock in `zone` names, for a wall clock that fits an i64.
fn probe_to_utc(
    zone: &str,
    wall: i64,
    localize: Option<crate::TzLocalizeFn>,
    session_zone: Option<&str>,
) -> Option<i64> {
    if let Some((secs, _)) = crate::tz_abbrevs::session_meaning(zone, wall, session_zone) {
        return Some(wall - secs * 1_000_000);
    }
    if let Some(off) = super::datetime::resolve_zone_offset(zone) {
        return Some(wall - off);
    }
    // an abbreviation, the session zone's own first
    if let Some((secs, _)) = crate::tz_abbrevs::resolve(zone, wall, session_zone) {
        return Some(wall - secs * 1_000_000);
    }
    localize.and_then(|f| f(zone, wall))
}

/// A wall-clock reading in `zone` as a UTC instant. The wall clock may lie past an i64 when
/// the instant does not (`294247-01-10 13:00:54` in Tokyo).
pub(crate) fn wall_to_instant(
    zone: &str,
    wall: i128,
    localize: Option<crate::TzLocalizeFn>,
    session_zone: Option<&str>,
) -> ZoneInstant {
    if crate::replay_mode::older_release() {
        return match i64::try_from(wall) {
            Ok(w) => old_release_shift(zone, w, localize, session_zone),
            Err(_) => ZoneInstant::OutOfRange,
        };
    }
    let cycles = if wall > i128::from(PROBE_MAX) {
        (wall - i128::from(PROBE_MAX)) / CYCLE + 1
    } else {
        0
    };
    // a wall clock this far back names no instant in range, whatever the zone
    let probe = wall - cycles * CYCLE;
    let Ok(probe) = i64::try_from(probe).map(|p| p.max(TS_MIN - 2 * DAY)) else {
        return ZoneInstant::OutOfRange;
    };
    let Some(utc) = probe_to_utc(zone, probe, localize, session_zone) else {
        return ZoneInstant::UnknownZone;
    };
    // the offset found at the probe, applied to the wall clock itself
    instant(wall - i128::from(probe - utc))
}

/// The shift a release before 9.2.0 made, its overflow wrapping as a release build's did.
fn old_release_shift(
    zone: &str,
    wall: i64,
    localize: Option<crate::TzLocalizeFn>,
    session_zone: Option<&str>,
) -> ZoneInstant {
    if let Some((secs, _)) = crate::tz_abbrevs::session_meaning(zone, wall, session_zone) {
        return ZoneInstant::At(wall.wrapping_sub(secs.wrapping_mul(1_000_000)));
    }
    if let Some(off) = super::datetime::resolve_zone_offset(zone) {
        return ZoneInstant::At(wall.wrapping_sub(off));
    }
    if let Some((secs, _)) = crate::tz_abbrevs::resolve(zone, wall, session_zone) {
        return ZoneInstant::At(wall.wrapping_sub(secs.wrapping_mul(1_000_000)));
    }
    // the host's own arithmetic overflows near the edge; read the offset where it does not
    let probe = wall.min(PROBE_MAX);
    localize
        .and_then(|f| f(zone, probe))
        .map_or(ZoneInstant::UnknownZone, |utc| {
            ZoneInstant::At(wall.wrapping_sub(probe - utc))
        })
}

/// A day count's midnight as a wall clock, exact for any day.
pub(crate) fn day_wall(days: i32) -> i128 {
    i128::from(days) * i128::from(DAY)
}

/// A date's midnight as a timestamp, its infinities kept; a day past the last timestamp SPG
/// holds is PG's `date out of range for timestamp`. A statement a release before 9.2.0 logged
/// replays to the i64 its multiply wrapped to.
pub(crate) fn date_midnight(days: i32) -> Result<i64, super::EvalError> {
    match days {
        i32::MAX => Ok(i64::MAX),
        i32::MIN => Ok(i64::MIN),
        _ if crate::replay_mode::older_release() => Ok(i64::from(days).wrapping_mul(DAY)),
        _ => finite_instant(day_wall(days)).ok_or_else(|| super::EvalError::TypeMismatch {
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

/// Whether a timestamp read from `days` lies in range: the first instant bounds it, so a fraction
/// may round onto it from the day before (matches PG18 behavior); a statement a release before
/// 9.2.0 logged was bounded by the day.
pub(crate) fn read_in_range(days: i32, t: i64) -> bool {
    super::format::date_days_in_pg_range(days)
        || (!crate::replay_mode::older_release() && t >= TS_MIN)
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
pub(crate) fn out_of_range(message: alloc::string::String) -> super::EvalError {
    super::EvalError::Raised {
        sqlstate: "22008".into(),
        message,
    }
}

/// The error a timestamp literal outside the range raises; the host puts the caret under it.
pub(crate) fn literal_out_of_range(txt: &str) -> super::EvalError {
    super::EvalError::TypeMismatch {
        detail: alloc::format!("timestamp out of range: \"{}\"", txt.trim()),
    }
}

/// The instant a timestamptz literal names, a reading with no offset being a wall clock in
/// `zone` (`None` for UTC). `None` when the text is no timestamp; an error when the instant lies
/// outside the range, the wall clock itself possibly past an i64 (matches PG18 behavior:
/// `'4714-11-23 23:00 BC'` is in range in New York, `'4714-11-24 00:00 BC'` is not in Tokyo).
pub(crate) fn literal_instant(
    txt: &str,
    order: super::DateOrder,
    zone: Option<&str>,
    ctx: &super::EvalContext<'_>,
) -> Option<Result<i64, super::EvalError>> {
    let parsed = super::format::parse_timestamp_literal_tz_ordered(txt, order);
    let older = crate::replay_mode::older_release();
    match parsed {
        Some((t, true)) if older || t == i64::MAX || t == i64::MIN => return Some(Ok(t)),
        None if older => return None,
        _ => {}
    }
    let (days, day_micros, tz) = super::format::parse_timestamp_parts(txt, order)?;
    let wall = day_wall(days) + i128::from(day_micros);
    let at = match (tz, zone) {
        (Some(off), _) => instant(wall - i128::from(off)),
        (None, Some(z)) => match ctx.zone_wall_to_utc(z, wall) {
            ZoneInstant::UnknownZone => instant(wall),
            at => at,
        },
        (None, None) => instant(wall),
    };
    Some(at.ok().ok_or_else(|| literal_out_of_range(txt)))
}

/// A date or timestamp cast to timestamptz in a session on `zone`: its wall clock there. `None`
/// leaves the cast to the general path; PG's own sentences when the instant is out of range.
pub(crate) fn wall_value_to_instant(
    v: &spg_storage::Value<'_>,
    zone: &str,
    ctx: &super::EvalContext<'_>,
) -> Option<Result<i64, super::EvalError>> {
    use spg_storage::Value;
    let (wall, date) = match v {
        Value::Date(d) if *d != i32::MAX && *d != i32::MIN => (day_wall(*d), true),
        Value::Timestamp(t) if *t != i64::MAX && *t != i64::MIN => (i128::from(*t), false),
        _ => return None,
    };
    match ctx.zone_wall_to_utc(zone, wall) {
        ZoneInstant::At(t) => Some(Ok(t)),
        ZoneInstant::OutOfRange => Some(Err(super::EvalError::TypeMismatch {
            detail: if date {
                "date out of range for timestamp".into()
            } else {
                "timestamp out of range".into()
            },
        })),
        ZoneInstant::UnknownZone => None,
    }
}

/// The instant, or PG's `timestamp out of range` (an unknown zone included).
pub(crate) fn in_range(at: ZoneInstant) -> Result<i64, super::EvalError> {
    at.ok().ok_or_else(|| super::EvalError::TypeMismatch {
        detail: "timestamp out of range".into(),
    })
}

/// A wall clock in `zone` (none: UTC) as an instant in range; a zone the lookup does not know
/// is taken as `east` micros east of UTC.
pub(crate) fn wall_in_zone(
    ctx: &super::EvalContext<'_>,
    zone: Option<&str>,
    wall: i128,
    east: i64,
) -> Result<i64, super::EvalError> {
    in_range(match zone.map(|z| ctx.zone_wall_to_utc(z, wall)) {
        None | Some(ZoneInstant::UnknownZone) => instant(wall - i128::from(east)),
        Some(at) => at,
    })
}

/// The value `timezone(zone, v)` shifts for a date or a text: the instant it names, a date's
/// midnight and a zoneless text read in the session zone; any other value as it is.
pub(crate) fn timezone_source(
    arg: &Value<'_>,
    ctx: &super::EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    Ok(match arg {
        Value::Date(i32::MAX) => Value::Timestamp(i64::MAX),
        Value::Date(i32::MIN) => Value::Timestamp(i64::MIN),
        Value::Date(d) => Value::Timestamp(session_instant(day_wall(*d), ctx)?),
        Value::Text(s) => {
            let coercion = super::SessionCoercion::from_ctx(ctx);
            let order = ctx.render_style.date_order;
            let utc = crate::tz_abbrevs::zoned_text_instant(s, coercion.as_ref())
                .map(Ok)
                .or_else(|| {
                    let (m, had_tz) = super::parse_timestamp_literal_tz_ordered_pub(s, order)?;
                    Some(if had_tz {
                        Ok(m)
                    } else {
                        session_instant(i128::from(m), ctx)
                    })
                });
            utc.transpose()?.map_or(Value::Null, Value::Timestamp)
        }
        other => other.clone().into_owned(),
    })
}

/// The instant a wall clock names in the session zone.
fn session_instant(wall: i128, ctx: &super::EvalContext<'_>) -> Result<i64, EvalError> {
    wall_in_zone(ctx, ctx.session_zone(), wall, 0)
}
