//! The fractional seconds of a PostgreSQL date/time input, in microseconds.

use super::DateOrder;

/// The digits after a seconds field's `.` as microseconds, rounded to the nearest one with
/// ties to even, as PostgreSQL 18.6 reads them: `.1234567` is 123457 and `.9999995` is
/// 1000000, a whole second the caller carries. A `.` with no digits after it is zero. None
/// unless `digits` is all ASCII digits.
pub(crate) fn fraction_micros(digits: &str) -> Option<i64> {
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if digits.is_empty() {
        return Some(0);
    }
    // a statement a release before 9.2.0 logged replays to the value it stored then, the
    // digits past the sixth dropped
    let digits = match digits.get(..6) {
        Some(six) if crate::replay_mode::older_release() => six,
        _ => digits,
    };
    if digits.len() <= 6 {
        let n: i64 = digits.parse().ok()?;
        return Some(n * 10_i64.pow(6 - digits.len() as u32));
    }
    let frac: f64 = alloc::format!("0.{digits}").parse().ok()?;
    Some((frac * 1_000_000.0).round_ties_even() as i64)
}

/// An interval's text as this statement reads it: a statement a release before 9.2.0 logged
/// replays with the seconds' digits past the sixth cut, the value it stored then.
pub(crate) fn interval_text(s: &str) -> Option<(i32, i32, i64)> {
    if crate::replay_mode::older_release() {
        return spg_sql::parser::parse_interval_text_before_920(s);
    }
    spg_sql::parser::parse_interval_text(s)
}

/// An interval's text as this statement reads it, as a value; a refusal names the text.
pub(crate) fn interval(s: &str) -> Result<spg_storage::Value<'static>, super::EvalError> {
    let (months, days, micros) =
        interval_text(s).ok_or_else(|| super::EvalError::TypeMismatch {
            detail: spg_sql::interval_typmod::input_error(s),
        })?;
    let kind = spg_storage::IntervalKind::from_fields(months, days, micros);
    Ok(spg_storage::Value::Interval {
        months,
        days,
        micros,
        kind,
    })
}

/// A well-formed timestamp whose wall clock or instant, its fraction rounded, is past the
/// last microsecond SPG's timestamp holds, `294247-01-10 04:00:54.775806`:
/// `294247-01-10 04:00:54.7758066` rounds onto the extreme, or whose instant is before the first
/// (`4714-11-24 00:00+01 BC`). PostgreSQL's own range runs on to 294276-12-31.
pub(super) fn timestamp_text_overflows(text: &str) -> bool {
    super::format::parse_timestamp_parts(text, DateOrder::Mdy).is_some_and(|(days, micros, tz)| {
        instant_micros(days, micros, tz).is_none_or(|t| t < super::zone_wall::TS_MIN)
    })
}

/// Microseconds from 1970 a finite input names: None past what an i64 holds, and on either
/// extreme, which are the infinities. A statement a release before 9.2.0 logged replays to the
/// infinity it stored then.
pub(super) fn finite_micros(t: Option<i64>) -> Option<i64> {
    if crate::replay_mode::older_release() {
        return t;
    }
    t.filter(|&t| t != i64::MAX && t != i64::MIN)
}

/// The wall clock `day_micros` into day `days`, unchecked against the infinities.
fn local_micros(days: i32, day_micros: i64) -> Option<i64> {
    i64::from(days)
        .checked_mul(86_400_000_000)?
        .checked_add(day_micros)
}

/// The wall clock `day_micros` into day `days`.
pub(super) fn wall_micros(days: i32, day_micros: i64) -> Option<i64> {
    finite_micros(local_micros(days, day_micros))
}

/// The instant of that wall clock in a zone `tz` east of UTC; only the instant has to be
/// finite, so `294247-01-10 04:00:54.775807+01` is one.
pub(super) fn instant_micros(days: i32, day_micros: i64, tz: Option<i64>) -> Option<i64> {
    finite_micros(local_micros(days, day_micros)?.checked_sub(tz.unwrap_or(0)))
}

/// The day a timestamp's text names, as PostgreSQL's date input reads it: the time of day and
/// zone after it are checked but change nothing, so `2020-12-31 23:59:59.9999995` and
/// `2020-01-01 23:00-05` keep their day. None for a day outside the date range
/// (`4714-11-23 00:00 BC`). A statement a release before 9.2.0 logged read the instant, in
/// UTC, and took its day.
pub(crate) fn parse_date_of_timestamp_literal(s: &str) -> Option<i32> {
    if crate::replay_mode::older_release() {
        let t = super::parse_timestamp_literal(s)?;
        return i32::try_from(t.div_euclid(86_400_000_000)).ok();
    }
    super::format::parse_timestamp_parts(s, DateOrder::Mdy)
        .map(|(days, _, _)| days)
        .filter(|&d| super::format::date_days_in_pg_range(d))
}

#[cfg(test)]
mod tests {
    use super::fraction_micros;

    #[test]
    fn rounds_past_the_microsecond() {
        assert_eq!(fraction_micros("5"), Some(500_000));
        assert_eq!(fraction_micros("123456"), Some(123_456));
        assert_eq!(fraction_micros("1234567"), Some(123_457));
        assert_eq!(fraction_micros("1234565"), Some(123_456));
        assert_eq!(fraction_micros("1234575"), Some(123_458));
        assert_eq!(fraction_micros("9999995"), Some(1_000_000));
        assert_eq!(fraction_micros("12345678901234"), Some(123_457));
        assert_eq!(fraction_micros(""), Some(0));
        assert_eq!(fraction_micros("12a"), None);
    }
}
