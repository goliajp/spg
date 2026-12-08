//! `make_timestamp`'s fields read as a wall clock, and PG's words for those out of range.

use super::{TS_MIN, ZoneInstant, day_wall, in_range};
use crate::eval::EvalError;

/// `make_timestamp`'s fields as a wall clock, a negative year counting back from 1 BC as PG's
/// does. Its range is PG's own (a timestamptz's wall clock may pass SPG's) or, for a plain
/// timestamp, the range the value itself is held in.
pub(crate) fn make_wall(
    (y, mo, d): (i64, i64, i64),
    (h, mi, s): (i64, i64, f64),
    plain: bool,
) -> Result<i128, EvalError> {
    let field = |m: alloc::string::String| EvalError::TypeMismatch { detail: m };
    // a statement a release before 9.2.0 logged read a negative year as an astronomical one
    let astro = if y < 0 && !crate::replay_mode::older_release() {
        y + 1
    } else {
        y
    };
    let leap = (astro % 4 == 0 && astro % 100 != 0) || astro % 400 == 0;
    let max_day = match mo {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + i64::from(leap),
        _ => 0,
    };
    let astro = i32::try_from(astro).ok().filter(|_| y != 0);
    let Some(astro) = astro.filter(|_| (1..=12).contains(&mo) && d >= 1 && d <= max_day) else {
        return Err(field(alloc::format!(
            "date field value out of range: {y}-{mo:02}-{d:02}"
        )));
    };
    if !(0..=23).contains(&h) || !(0..=59).contains(&mi) || !(0.0..60.0).contains(&s) {
        return Err(field("make_timestamp(): time field out of range".into()));
    }
    let days = crate::eval::days_from_civil(astro, mo as u32, d as u32);
    let wall =
        day_wall(days) + i128::from(h * 3_600_000_000 + mi * 60_000_000 + (s * 1_000_000.0) as i64);
    let end = if plain {
        i128::from(i64::MAX)
    } else {
        day_wall(crate::eval::days_from_civil(294_277, 1, 1))
    };
    if crate::replay_mode::older_release() || (i128::from(TS_MIN)..end).contains(&wall) {
        return Ok(wall);
    }
    Err(field(alloc::format!(
        "timestamp out of range: {y}-{mo:02}-{d:02} {h}:{mi:02}:{}",
        seconds_g(s)
    )))
}

/// Seconds as C's `%02g` prints them: six significant digits, no trailing zeros.
fn seconds_g(s: f64) -> alloc::string::String {
    if s.fract() == 0.0 {
        return alloc::format!("{:02}", s as i64);
    }
    let decimals = if s >= 10.0 { 4 } else { 5 };
    let t = alloc::format!("{s:.decimals$}");
    alloc::string::String::from(t.trim_end_matches('0'))
}

/// A made timestamp's instant, or PG's sentence for one the zone puts out of range.
pub(crate) fn made_instant(
    at: ZoneInstant,
    unknown_zone: alloc::string::String,
) -> Result<spg_storage::Value<'static>, EvalError> {
    match at {
        ZoneInstant::UnknownZone => Err(EvalError::TypeMismatch {
            detail: unknown_zone,
        }),
        at => in_range(at).map(spg_storage::Value::Timestamp),
    }
}
