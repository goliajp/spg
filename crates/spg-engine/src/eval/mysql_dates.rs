//! A string MySQL reads as a date or datetime, as its date functions and
//! `+ INTERVAL` do: the parts are separated by any punctuation (`2020/3/4
//! 5:6`) or are one run of digits (`20200304`), a two-digit year is in
//! 1970 to 2069, and what follows is cut with warning 1292. A string that is
//! no date is NULL, with that warning. Measured on MySQL 9.7.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::ExtractField;
use spg_storage::Value;

use super::EvalError;
use crate::mysql_time::Read;

const DAY: i64 = 86_400_000_000;

/// What a string reads as, its month or day 0 in an incomplete date.
struct Parts {
    y: i32,
    m: u32,
    d: u32,
    /// Microseconds into the day, of a string with a time.
    time: Option<i64>,
    /// Whether something follows it.
    cut: bool,
}

fn full_year(y: u32, digits: usize) -> i32 {
    let y = y.cast_signed();
    match digits {
        1 | 2 if y < 70 => 2000 + y,
        1 | 2 => 1900 + y,
        _ => y,
    }
}

/// The leading digits of `s`, at most `max`, and the rest.
fn digits(s: &str, max: usize) -> (&str, &str) {
    let n = s.bytes().take(max).take_while(u8::is_ascii_digit).count();
    s.split_at(n)
}

fn number(s: &str) -> u32 {
    s.parse().unwrap_or(0)
}

/// `.5` as 500000, and the rest.
fn fraction(s: &str) -> (i64, &str) {
    let Some(f) = s.strip_prefix('.') else {
        return (0, s);
    };
    let (run, rest) = digits(f, usize::MAX);
    (crate::mysql_time::micros(run), rest)
}

fn read(s: &str) -> Option<Parts> {
    let s = s.trim_start();
    let (run, after) = digits(s, usize::MAX);
    let parts: Vec<u32>;
    let (y, micros, rest);
    if run.len() > 4 {
        let year = if run.len() == 8 || run.len() >= 14 {
            4
        } else {
            2
        };
        let (head, mut tail) = run.split_at(year);
        y = full_year(number(head), year);
        let mut pairs = Vec::new();
        while !tail.is_empty() && pairs.len() < 5 {
            let (pair, after) = digits(tail, 2);
            pairs.push(number(pair));
            tail = after;
        }
        (parts, (micros, rest)) = (pairs, fraction(after));
    } else {
        y = full_year(number(run), run.len());
        let (mut found, mut at) = (Vec::new(), after);
        for i in 0..5 {
            let after = match i {
                // the date's end: spaces, or a T
                2 => match at.strip_prefix('T') {
                    Some(t) => t,
                    None => at.trim_start(),
                },
                _ => at.trim_start_matches(|c: char| c.is_ascii_punctuation()),
            };
            let (run, next) = digits(after, 2);
            if run.is_empty() || after.len() == at.len() {
                break;
            }
            found.push(number(run));
            at = next;
        }
        (parts, (micros, rest)) = match found.len() {
            5 => (found, fraction(at)),
            _ => (found, (0, at)),
        };
    }
    let &[m, d, ref clock @ ..] = parts.as_slice() else {
        return None;
    };
    let at = |i: usize| clock.get(i).copied().unwrap_or(0);
    if m > 12 || at(0) > 23 || at(1) > 59 || at(2) > 59 {
        return None;
    }
    if d > super::days_in_month(y, m.max(1)) && !(m == 0 && d <= 31) {
        return None;
    }
    let seconds = i64::from(at(0) * 3600 + at(1) * 60 + at(2));
    Some(Parts {
        y,
        m,
        d,
        time: (!clock.is_empty()).then_some(seconds * 1_000_000 + micros),
        cut: !rest.trim_end().is_empty(),
    })
}

/// `s` as a DATE, or a DATETIME when it has a time; `None` when it is no
/// whole date.
pub(super) fn value(s: &str) -> Option<Value<'static>> {
    whole(s).map(|(v, _)| v)
}

/// [`value`], and whether something follows the date.
pub(crate) fn whole(s: &str) -> Option<(Value<'static>, bool)> {
    let r = read(s).filter(|r| r.m > 0 && r.d > 0)?;
    let days = super::days_from_civil(r.y, r.m, r.d);
    let v = match r.time {
        Some(us) => Value::Timestamp(i64::from(days) * DAY + us),
        None => Value::Date(days),
    };
    Some((v, r.cut))
}

/// What EXTRACT takes `field` from: a time of day for one of its parts,
/// else a date; NULL, with a warning, when `s` is none.
pub(super) fn extracted(s: &str, field: &ExtractField) -> Result<Value<'static>, EvalError> {
    let of_day = time_part(0, field).is_some();
    let v = match value(s) {
        Some(v @ Value::Timestamp(_)) => Some(v),
        _ if of_day => match crate::mysql_time::read(&Value::text(String::from(s))) {
            Some((Read::Exact(us) | Read::Clamped(us) | Read::Trailing(us), _)) => {
                Some(Value::Time(us))
            }
            _ => None,
        },
        v => v,
    };
    if v.is_none() && of_day {
        crate::mysql_truncation::note_message(alloc::format!(
            "Truncated incorrect time value: '{s}'"
        ));
    } else if v.is_none() {
        crate::mysql_truncation::note_datetime(s);
    }
    crate::mysql_truncation::check()?;
    Ok(v.unwrap_or(Value::Null))
}

/// The `field` EXTRACT takes of a TIME of `us` microseconds, its units side
/// by side (`HOUR_MINUTE` of 05:06 is 506), with the time's sign.
pub(super) fn time_part(us: i64, field: &ExtractField) -> Option<i64> {
    let of = us.abs();
    let (h, m, s, f) = (
        of / 3_600_000_000,
        of / 60_000_000 % 60,
        of / 1_000_000 % 60,
        of % 1_000_000,
    );
    let n = match field {
        ExtractField::Hour => h,
        ExtractField::Minute => m,
        ExtractField::Second => s,
        ExtractField::Microsecond => f,
        ExtractField::Other(name) => match name.to_ascii_lowercase().as_str() {
            "hour_minute" => h * 100 + m,
            "hour_second" => h * 10_000 + m * 100 + s,
            "hour_microsecond" => (h * 10_000 + m * 100 + s) * 1_000_000 + f,
            "minute_second" => m * 100 + s,
            "minute_microsecond" => (m * 100 + s) * 1_000_000 + f,
            "second_microsecond" => s * 1_000_000 + f,
            _ => return None,
        },
        _ => return None,
    };
    Some(if us < 0 { -n } else { n })
}

/// Which of the `n` arguments of date function `name` are dates, a number
/// among them read as its digits; `None` for a count it does not take. A
/// unit, a count (TIMESTAMPADD's second) and FROM_UNIXTIME's seconds are none.
pub(super) fn positions(name: &str, n: usize) -> Option<&'static [usize]> {
    let (counts, at): (_, &[usize]) = match name {
        "date" | "day" | "dayname" | "dayofmonth" | "dayofweek" | "dayofyear" | "last_day"
        | "month" | "monthname" | "quarter" | "to_days" | "to_seconds" | "weekday"
        | "weekofyear" | "year" => (1..=1, &[0]),
        "timestamp" | "week" | "yearweek" => (1..=2, &[0]),
        "addtime" | "date_format" | "subtime" | "time_format" => (2..=2, &[0]),
        "adddate" | "date_add" | "date_sub" | "subdate" => (2..=3, &[0]),
        "convert_tz" => (3..=3, &[0]),
        "datediff" | "timediff" => (2..=2, &[0, 1]),
        "timestampdiff" => (3..=3, &[1, 2]),
        "timestampadd" => (3..=3, &[2]),
        _ => return None,
    };
    counts.contains(&n).then_some(at)
}

/// How a date function reads its string arguments.
pub(super) enum Arguments {
    Read(Vec<Value<'static>>),
    Answer(Value<'static>),
}

/// The arguments of the date function `name`, the strings at `positions`
/// read as dates; `None` when there are none.
pub(super) fn arguments(
    name: &str,
    args: &[Value<'_>],
    positions: &[usize],
) -> Result<Option<Arguments>, EvalError> {
    let datetime = matches!(
        name,
        "adddate"
            | "convert_tz"
            | "date_add"
            | "date_format"
            | "date_sub"
            | "subdate"
            | "timestamp"
            | "timestampadd"
            | "timestampdiff"
    );
    if matches!(name, "addtime" | "subtime" | "time_format" | "timediff")
        || !positions
            .iter()
            .any(|p| matches!(args.get(*p), Some(Value::Text(_))))
    {
        return Ok(None);
    }
    let mut out: Vec<Value<'static>> = args.iter().map(|a| a.clone().into_owned()).collect();
    for p in positions {
        let Some(Value::Text(s)) = args.get(*p) else {
            continue;
        };
        let r = read(s);
        let part = match (&r, name) {
            (Some(r), "year") if r.y > 0 => Some(r.y),
            (Some(r), "month") if r.y > 0 => Some(r.m.cast_signed()),
            (Some(r), "quarter") if r.y > 0 && r.m == 0 => Some(0),
            (Some(r), "day" | "dayofmonth") if r.y > 0 => Some(r.d.cast_signed()),
            _ => None,
        };
        let v = value(s);
        if r.is_none_or(|r| r.cut) || (v.is_none() && part.is_none()) {
            crate::mysql_truncation::note_message(if datetime {
                alloc::format!("Incorrect datetime value: '{s}'")
            } else {
                alloc::format!("Truncated incorrect date value: '{s}'")
            });
            crate::mysql_truncation::check()?;
        }
        match (part, v) {
            (Some(part), _) => return Ok(Some(Arguments::Answer(Value::Int(part)))),
            (None, Some(v)) => out[*p] = v,
            (None, None) => return Ok(Some(Arguments::Answer(Value::Null))),
        }
    }
    Ok(Some(Arguments::Read(out)))
}

/// TO_SECONDS: the seconds since year 0.
pub(super) fn to_seconds(v: &Value<'_>) -> Value<'static> {
    let us = match v {
        Value::Date(d) => i64::from(*d) * DAY,
        Value::Timestamp(t) => *t,
        _ => return Value::Null,
    };
    Value::BigInt(us.div_euclid(1_000_000) + 719_528 * 86_400)
}
