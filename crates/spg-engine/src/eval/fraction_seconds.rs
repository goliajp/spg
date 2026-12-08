//! The fractional seconds of a PostgreSQL date/time input, in microseconds.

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
