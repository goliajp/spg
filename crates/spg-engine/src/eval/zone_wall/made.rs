//! `make_timestamp`'s fields read as a wall clock, and PG's words for those out of range.

use super::{DAY, TS_MIN, ZoneInstant, day_wall, in_range};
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
    // a statement a release before 9.2.0 logged cut the seconds at the microsecond and took
    // no hour 24 or 60th second
    let older = crate::replay_mode::older_release();
    let micros = if older {
        (s * 1_000_000.0) as i64
    } else {
        (s * 1_000_000.0).round_ties_even() as i64
    };
    let clock = if older {
        (0..=23).contains(&h) && (0..=59).contains(&mi) && (0.0..60.0).contains(&s)
    } else {
        // the clock may read the next day's midnight, `24:00:00` or `23:59:60`
        (0..=24).contains(&h)
            && (0..=59).contains(&mi)
            && (0.0..=60.0).contains(&s)
            && (h * 60 + mi) * 60_000_000 + micros <= DAY
    };
    if !clock {
        return Err(field(alloc::format!(
            "time field value out of range: {h}:{mi:02}:{}",
            seconds_g(s)
        )));
    }
    let days = crate::eval::days_from_civil(astro, mo as u32, d as u32);
    let wall = day_wall(days) + i128::from(h * 3_600_000_000 + mi * 60_000_000 + micros);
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

/// Seconds as C's `%02g` prints them: six significant digits, trailing zeros dropped, an
/// exponent below 1e-4 or from 1e6, at least two characters (matches PG18 behavior).
fn seconds_g(s: f64) -> alloc::string::String {
    use alloc::string::String;
    if s.is_nan() {
        return "NaN".into();
    }
    if s.is_infinite() {
        return (if s > 0.0 { "Infinity" } else { "-Infinity" }).into();
    }
    if s == 0.0 {
        return "00".into();
    }
    // the exponent of the value rounded to six significant digits
    let sci = alloc::format!("{s:.5e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let trim = |t: &str| -> String {
        if t.contains('.') {
            String::from(t.trim_end_matches('0').trim_end_matches('.'))
        } else {
            String::from(t)
        }
    };
    let out = if (-4..6).contains(&exp) {
        let decimals = (5 - exp) as usize;
        trim(&alloc::format!("{s:.decimals$}"))
    } else {
        let sign = if exp < 0 { '-' } else { '+' };
        alloc::format!("{}e{sign}{:02}", trim(mantissa), exp.unsigned_abs())
    };
    if out.len() < 2 {
        alloc::format!("0{out}")
    } else {
        out
    }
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
