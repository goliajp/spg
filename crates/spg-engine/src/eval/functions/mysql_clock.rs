//! The time MySQL's HOUR, MINUTE, SECOND and MICROSECOND read from a value: a
//! TIME's own (past 24 hours or negative), a DATETIME's time of day, a DATE's
//! midnight, and text or a number read as one of those: `'2020-01-01 10:20:30'`,
//! `102030` and `'10:20:30'` are all 10:20:30, `30` thirty seconds. What MySQL
//! cannot read as a time is NULL.

use spg_storage::Value;

const DAY: i64 = 86_400_000_000;

/// `v`'s time in microseconds, its sign dropped; `None` for NULL or what is no time.
pub(super) fn time_us(v: &Value<'_>) -> Option<i64> {
    let us = match v {
        Value::Time(us) | Value::TimeTz { us, .. } => *us,
        Value::Timestamp(t) => t.rem_euclid(DAY),
        Value::Date(_) => 0,
        Value::Bool(b) => i64::from(*b) * 1_000_000,
        Value::SmallInt(_)
        | Value::Int(_)
        | Value::BigInt(_)
        | Value::Numeric { .. }
        | Value::Float(_) => digits(crate::eval::value_to_text(v).as_str())?,
        Value::Text(s) => text(s.trim())?,
        _ => return None,
    };
    Some(us.abs())
}

/// Text: a datetime's time after the space, a date's midnight, `H:MM[:SS[.f]]`, or a number.
fn text(s: &str) -> Option<i64> {
    if s.contains('-') && !s.starts_with('-') {
        let Some((date, time)) = s.split_once(' ') else {
            return crate::eval::parse_date_literal(s.get(..10)?).map(|_| 0);
        };
        crate::eval::parse_date_literal(date)?;
        return super::mysql_time_operand_us(&Value::text(time.trim()));
    }
    if s.contains(':') {
        return super::mysql_time_operand_us(&Value::text(s));
    }
    digits(s)
}

/// A number MySQL reads as a time: `[H]HMMSS[.ffffff]` up to 838 hours, or from
/// twelve digits on a `[YY]YYMMDDHHMMSS` datetime.
fn digits(s: &str) -> Option<i64> {
    let s = s.strip_prefix('-').unwrap_or(s);
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    let n: i64 = whole.parse().ok()?;
    if whole.len() >= 12 {
        return match super::mysql_int_as_temporal(n)? {
            Value::Timestamp(t) => Some(t.rem_euclid(DAY)),
            _ => None,
        };
    }
    let micros: i64 = alloc::format!("{frac:0<6}").get(..6)?.parse().ok()?;
    let (h, m, sec) = (n / 10_000, n / 100 % 100, n % 100);
    (m < 60 && sec < 60 && h <= 838).then(|| (h * 3600 + m * 60 + sec) * 1_000_000 + micros)
}
