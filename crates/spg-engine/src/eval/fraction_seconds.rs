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

/// A well-formed timestamp whose instant, its fraction rounded, is past the last one a
/// timestamp holds (`294276-12-31 23:59:59.9999995`).
pub(super) fn timestamp_text_overflows(text: &str) -> bool {
    super::format::parse_timestamp_parts(text, DateOrder::Mdy).is_some_and(|(days, micros, tz)| {
        i64::from(days)
            .checked_mul(86_400_000_000)
            .and_then(|t| t.checked_add(micros))
            .and_then(|t| t.checked_sub(tz.unwrap_or(0)))
            .is_none()
    })
}

/// The day a timestamp's text names, as PostgreSQL's date input reads it: the time of day and
/// zone after it are checked but change nothing, so `2020-12-31 23:59:59.9999995` and
/// `2020-01-01 23:00-05` keep their day. A statement a release before 9.2.0 logged read the
/// instant, in UTC, and took its day.
pub(crate) fn parse_date_of_timestamp_literal(s: &str) -> Option<i32> {
    if crate::replay_mode::older_release() {
        let t = super::parse_timestamp_literal(s)?;
        return i32::try_from(t.div_euclid(86_400_000_000)).ok();
    }
    super::format::parse_timestamp_parts(s, DateOrder::Mdy).map(|(days, _, _)| days)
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
