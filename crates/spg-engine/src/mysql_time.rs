//! MySQL's TIME is a signed duration from -838:59:59 to 838:59:59, not a
//! time of day: `'35:20:30'`, `'-1:02:03'`, `'3 10:00:00'` (days first) and
//! the number `102030` are all TIMEs, as MySQL 9.7 reads them. A value past
//! the range is clamped to it, a minute or second past 59 is no time.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::CastTarget;
use spg_storage::{ColumnSchema, DataType, Value};

use crate::EngineError;

const SECOND: i64 = 1_000_000;
const HOUR: i64 = 3600 * SECOND;
const LIMIT: i64 = 838 * HOUR + 59 * 60 * SECOND + 59 * SECOND;

/// What a written value reads as.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Read {
    Exact(i64),
    /// a time followed by characters that are not part of it
    Trailing(i64),
    /// a written-out time past the range (`'900:00:00'`), clamped
    Clamped(i64),
    /// a number past the range (`8395959`), clamped
    Beyond(i64),
    /// a minute or a second past 59
    BadField,
    Junk,
}

fn signed(neg: bool, us: i64, beyond: bool) -> Read {
    let clamped = us.min(LIMIT);
    let v = if neg { -clamped } else { clamped };
    match (us > LIMIT, beyond) {
        (false, _) => Read::Exact(v),
        (true, false) => Read::Clamped(v),
        (true, true) => Read::Beyond(v),
    }
}

/// A fraction's digits as microseconds, the seventh rounding half up.
fn micros(frac: &str) -> i64 {
    let mut digits: String = frac.chars().take(7).collect();
    while digits.len() < 7 {
        digits.push('0');
    }
    (digits.parse::<i64>().unwrap_or(0) + 5) / 10
}

/// `hhmmss` right-aligned: `1020` is 00:10:20.
fn compact(n: u64, frac: i64) -> Option<i64> {
    hms(n / 10_000, n / 100 % 100, n % 100, frac)
}

fn hms(h: u64, m: u64, s: u64, frac: i64) -> Option<i64> {
    if m > 59 || s > 59 {
        return None;
    }
    let h = i64::try_from(h).ok()?;
    Some(h.saturating_mul(HOUR) + i64::try_from(m * 60 + s).ok()? * SECOND + frac)
}

fn read_text(s: &str) -> Read {
    let t = s.trim();
    let (neg, body) = t.strip_prefix('-').map_or((false, t), |r| (true, r));
    // a datetime gives its time of day
    if let Some((head, tail)) = body.split_once(' ')
        && head.contains('-')
    {
        return read_text(tail);
    }
    let (days, body) = match body.split_once(' ') {
        Some((d, rest)) if !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()) => {
            (d.parse::<i64>().ok(), rest.trim_start())
        }
        _ => (Some(0), body),
    };
    let Some(days) = days else {
        return Read::Junk;
    };
    let end = body
        .find(|c: char| !(c.is_ascii_digit() || c == ':' || c == '.'))
        .unwrap_or(body.len());
    let (core, rest) = body.split_at(end);
    let (clock, frac) = core.split_once('.').unwrap_or((core, ""));
    let fields: Vec<&str> = clock.split(':').collect();
    if clock.is_empty() || frac.contains(['.', ':']) || fields.iter().any(|f| f.is_empty()) {
        return Read::Junk;
    }
    let frac = micros(frac);
    let num = |f: &str| f.parse::<u64>().ok();
    let us = match (fields.as_slice(), days) {
        // `'D hh'` names hours
        ([h], d) if d > 0 => match num(h) {
            Some(h) => hms(h, 0, 0, frac),
            None => return Read::Junk,
        },
        ([n], _) => match num(n).map(|n| compact(n, frac)) {
            Some(Some(us)) => return finish(signed(neg, us, false), rest),
            Some(None) => return Read::BadField,
            None => return Read::Junk,
        },
        ([h, m], _) => match (num(h), num(m)) {
            (Some(h), Some(m)) => hms(h, m, 0, frac),
            _ => return Read::Junk,
        },
        ([h, m, s], _) => match (num(h), num(m), num(s)) {
            (Some(h), Some(m), Some(s)) => hms(h, m, s, frac),
            _ => return Read::Junk,
        },
        _ => return Read::Junk,
    };
    let Some(us) = us else {
        return Read::BadField;
    };
    finish(
        signed(
            neg,
            days.saturating_mul(24 * HOUR).saturating_add(us),
            false,
        ),
        rest,
    )
}

fn finish(read: Read, rest: &str) -> Read {
    match read {
        Read::Exact(us) if !rest.is_empty() => Read::Trailing(us),
        r => r,
    }
}

/// A number as `hhmmss[.ffffff]`; `None` when `v` is not a number.
fn read_number(v: &Value<'_>) -> Option<(Read, String)> {
    let (neg, whole, frac) = match v {
        Value::SmallInt(n) => (*n < 0, u64::from(n.unsigned_abs()), 0),
        Value::Int(n) => (*n < 0, u64::from(n.unsigned_abs()), 0),
        Value::BigInt(n) => (*n < 0, n.unsigned_abs(), 0),
        Value::Numeric { .. } | Value::Float(_) | Value::Real(_) => {
            let shown = crate::eval::value_to_text(v);
            let digits = shown.trim_start_matches('-');
            let (w, f) = digits.split_once('.').unwrap_or((digits, ""));
            (shown.starts_with('-'), w.parse().ok()?, micros(f))
        }
        _ => return None,
    };
    let shown = crate::eval::value_to_text(v);
    let read = match compact(whole, frac) {
        Some(us) => signed(neg, us, true),
        None => Read::BadField,
    };
    Some((read, shown))
}

fn read(v: &Value<'_>) -> Option<(Read, String)> {
    match v {
        Value::Text(s) => Some((read_text(s), String::from(&**s))),
        _ => read_number(v),
    }
}

fn is_time(target: &CastTarget) -> bool {
    let CastTarget::Named(n) = target else {
        return false;
    };
    let base = n.split('(').next().unwrap_or(n).trim();
    base.eq_ignore_ascii_case("time") || base.eq_ignore_ascii_case("time without time zone")
}

/// `CAST(v AS TIME)` and `TIME(v)` in a MySQL session: what is no time is
/// NULL, what was clamped or cut short says so with warning 1292.
pub(crate) fn cast(v: &Value<'_>, target: &CastTarget, mysql: bool) -> Option<Value<'static>> {
    if !mysql || !is_time(target) {
        return None;
    }
    let (read, shown) = read(v)?;
    let warn = || {
        crate::mysql_truncation::note_warning(
            1292,
            &alloc::format!("Truncated incorrect time value: '{shown}'"),
        );
    };
    Some(match read {
        Read::Exact(us) => Value::Time(us),
        Read::Trailing(us) | Read::Clamped(us) => {
            warn();
            Value::Time(us)
        }
        Read::Beyond(_) | Read::BadField | Read::Junk => {
            warn();
            Value::Null
        }
    })
}

/// A value written to a TIME column in a MySQL session. Strict mode refuses
/// anything but an exact time (1292); `bend` (non-strict or IGNORE) stores
/// the clamped value or 00:00:00 and warns, as MySQL does.
pub(crate) fn for_column(
    v: Value<'static>,
    col: &ColumnSchema,
    row: usize,
    (mysql, bend): (bool, bool),
    warnings: &mut Vec<crate::MysqlWarning>,
) -> Result<Value<'static>, EngineError> {
    if !mysql || col.ty != DataType::Time {
        return Ok(v);
    }
    let Some((read, shown)) = read(&v) else {
        return Ok(v);
    };
    if let Read::Exact(us) = read {
        return Ok(Value::Time(us));
    }
    let name = &col.name;
    if !bend {
        return Err(EngineError::Unsupported(alloc::format!(
            "Incorrect time value: '{shown}' for column '{name}' at row {row}"
        )));
    }
    let (code, us) = match read {
        Read::Trailing(us) => (1265, us),
        Read::Clamped(us) | Read::Beyond(us) => (1264, us),
        Read::BadField => (1264, 0),
        Read::Exact(us) => (0, us),
        Read::Junk => (1265, 0),
    };
    let message = if code == 1265 {
        alloc::format!("Data truncated for column '{name}' at row {row}")
    } else {
        alloc::format!("Out of range value for column '{name}' at row {row}")
    };
    warnings.push(crate::MysqlWarning {
        level: "Warning",
        code,
        message,
    });
    Ok(Value::Time(us))
}

/// A TIME a function computed, held to the range. Past it MySQL warns 1292,
/// naming the input (`SEC_TO_TIME(4000000)`) or else the computed time
/// (`MAKETIME(900, 0, 0)`, `TIMEDIFF`).
pub(crate) fn computed(us: i64, input: Option<&str>) -> i64 {
    if us.abs() <= LIMIT {
        return us;
    }
    let shown = input.map_or_else(|| crate::eval::format_time(us), String::from);
    crate::mysql_truncation::note_warning(
        1292,
        &alloc::format!("Truncated incorrect time value: '{shown}'"),
    );
    us.clamp(-LIMIT, LIMIT)
}

/// ADDTIME / SUBTIME past the range, which MySQL's warning 6527 names by
/// the call, its arguments written as literals.
pub(crate) fn summed(us: i64, name: &str, args: &[Value<'_>]) -> i64 {
    if us.abs() <= LIMIT {
        return us;
    }
    let written: Vec<String> = args
        .iter()
        .map(|a| match a {
            Value::Text(_) | Value::Time(_) | Value::Date(_) | Value::Timestamp(_) => {
                alloc::format!("'{}'", crate::eval::value_to_text(a))
            }
            a => crate::eval::value_to_text(a),
        })
        .collect();
    let call = alloc::format!("{name}({})", written.join(","));
    crate::mysql_truncation::note_warning(
        6527,
        &alloc::format!("TIME value is out of range in '{call}'"),
    );
    us.clamp(-LIMIT, LIMIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(h: i64, m: i64, s: i64) -> i64 {
        h * HOUR + (m * 60 + s) * SECOND
    }

    #[test]
    fn reads_as_mysql_does() {
        assert_eq!(read_text("35:20:30"), Read::Exact(t(35, 20, 30)));
        assert_eq!(
            read_text("-1:02:03.25"),
            Read::Exact(-(t(1, 2, 3) + 250_000))
        );
        assert_eq!(read_text("3 10:00:00"), Read::Exact(t(82, 0, 0)));
        assert_eq!(read_text("1020"), Read::Exact(t(0, 10, 20)));
        assert_eq!(read_text("1:2"), Read::Exact(t(1, 2, 0)));
        assert_eq!(read_text("0:0:0.9999999"), Read::Exact(SECOND));
        assert_eq!(read_text("2020-01-02 10:00:00"), Read::Exact(t(10, 0, 0)));
        assert_eq!(read_text("900:00:00"), Read::Clamped(LIMIT));
        assert_eq!(read_text("35 1:00:00"), Read::Clamped(LIMIT));
        assert_eq!(read_text("8395959"), Read::Clamped(LIMIT));
        assert_eq!(read_text("10:70:00"), Read::BadField);
        assert_eq!(read_text("99"), Read::BadField);
        assert_eq!(read_text("12:30:45abc"), Read::Trailing(t(12, 30, 45)));
        assert_eq!(read_text("abc"), Read::Junk);
        assert_eq!(read_text("-"), Read::Junk);
        assert_eq!(read_text(""), Read::Junk);
    }
}
