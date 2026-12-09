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

/// `make_date`'s fields as a day: a negative year counts back from 1 BC, and the day must lie
/// between 4714-11-24 BC and 5874897-12-31, the messages naming the astronomical year (matches
/// PG18 behavior: `make_date(-4714, 11, 23)` is `date out of range: -4713-11-23`).
pub(crate) fn make_date((y, m, d): (i64, i64, i64)) -> Result<i32, EvalError> {
    let field = |y: i64| EvalError::TypeMismatch {
        detail: alloc::format!("date field value out of range: {y}-{m:02}-{d:02}"),
    };
    if y == 0 {
        return Err(field(y));
    }
    let y = if y < 0 { y + 1 } else { y };
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let max_day = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + i64::from(leap),
        _ => 0,
    };
    if !(1..=12).contains(&m) || d < 1 || d > max_day {
        return Err(field(y));
    }
    // a statement a release before 9.2.0 logged took any year
    let in_range = ((-4713, 11, 24)..=(5_874_897, 12, 31)).contains(&(y, m, d));
    if !in_range && !crate::replay_mode::older_release() {
        return Err(super::out_of_range(alloc::format!(
            "date out of range: {y}-{m:02}-{d:02}"
        )));
    }
    Ok(crate::eval::days_from_civil(y as i32, m as u32, d as u32))
}

/// Seconds as C's `%02g` prints them, at least two characters (matches PG18 behavior).
fn seconds_g(s: f64) -> alloc::string::String {
    let out = float_g(s);
    if out.len() < 2 {
        alloc::format!("0{out}")
    } else {
        out
    }
}

/// A double as C's `%g` prints it: six significant digits, trailing zeros dropped, an
/// exponent below 1e-4 or from 1e6.
pub(crate) fn float_g(s: f64) -> alloc::string::String {
    use alloc::string::String;
    if s.is_nan() {
        return "NaN".into();
    }
    if s.is_infinite() {
        return (if s > 0.0 { "Infinity" } else { "-Infinity" }).into();
    }
    if s == 0.0 {
        return "0".into();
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
    if (-4..6).contains(&exp) {
        let decimals = (5 - exp) as usize;
        trim(&alloc::format!("{s:.decimals$}"))
    } else {
        let sign = if exp < 0 { '-' } else { '+' };
        alloc::format!("{}e{sign}{:02}", trim(mantissa), exp.unsigned_abs())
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

/// `make_timestamptz`'s zone when it is a number: a sign then hours, `hhmm`, or `hh:mm[:ss]`,
/// read east of UTC as ISO writes it (unlike a POSIX zone name), the hours at most 15; a leading
/// digit is refused (matches PG18 behavior: `'+01'` is an hour east, `'01'` is no zone). `None`
/// for a zone name, and for a statement a release before 9.2.0 logged, which read the number
/// as a POSIX zone.
pub(crate) fn numeric_zone(z: &str) -> Option<Result<i64, EvalError>> {
    let first = z.chars().next()?;
    if crate::replay_mode::older_release() || !(first.is_ascii_digit() || "+-".contains(first)) {
        return None;
    }
    let raised = |message: alloc::string::String| EvalError::Raised {
        sqlstate: "22023".into(),
        message,
    };
    let syntax = || {
        raised(alloc::format!(
            "invalid input syntax for type numeric time zone: \"{z}\""
        ))
    };
    if first.is_ascii_digit() {
        return Some(Err(syntax()));
    }
    let parts: alloc::vec::Vec<Option<i64>> = z[1..]
        .split(':')
        .map(|p| {
            p.bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| p.parse().ok())
                .flatten()
        })
        .collect();
    let (h, m, s) = match parts[..] {
        [Some(v)] if z.len() > 3 => (v / 100, v % 100, 0),
        [Some(h)] => (h, 0, 0),
        [Some(h), Some(m)] => (h, m, 0),
        [Some(h), Some(m), Some(s)] => (h, m, s),
        _ => return Some(Err(syntax())),
    };
    if h > 15 || m >= 60 || s >= 60 {
        return Some(Err(raised(alloc::format!(
            "numeric time zone \"{z}\" out of range"
        ))));
    }
    let east = (h * 3600 + m * 60 + s) * 1_000_000;
    Some(Ok(if first == '-' { -east } else { east }))
}
