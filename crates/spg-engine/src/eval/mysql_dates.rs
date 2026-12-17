//! A string MySQL reads as a date or datetime, as its date functions and
//! `+ INTERVAL` do: the parts are separated by any punctuation (`2020/3/4
//! 5:6`) or are one run of digits (`20200304`), a two-digit year is in
//! 1970 to 2069, and what follows is cut with warning 1292. A string that is
//! no date is NULL, with that warning. Measured on MySQL 9.7.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, ExtractField};
use spg_storage::{DataType, Value};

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
        y = if run.len() == 1 {
            number(run).cast_signed()
        } else {
            full_year(number(run), run.len())
        };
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
    // `00-00-00` is the zero date, no day of 2000
    let y = if y == 2000 && m == 0 && d == 0 && seconds == 0 && micros == 0 && !s.starts_with('2') {
        0
    } else {
        y
    };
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

/// What a string reads as, each with whether something follows it.
pub(crate) enum Dated {
    /// The zero value it writes in any `sql_mode`.
    Zero(Value<'static>, bool),
    /// A DATE, or a DATETIME when it has a time.
    Whole(Value<'static>, bool),
}

/// `s` read once: its zero value or its whole date; `None` when it is
/// neither.
pub(crate) fn dated(s: &str) -> Option<Dated> {
    let r = read(s)?;
    if (r.y, r.m, r.d) == (0, 0, 0) {
        return match r.time {
            None => Some(Dated::Zero(Value::ZeroDate, r.cut)),
            Some(0) => Some(Dated::Zero(Value::ZeroTimestamp, r.cut)),
            Some(_) => None,
        };
    }
    if r.m == 0 || r.d == 0 {
        return None;
    }
    let days = super::days_from_civil(r.y, r.m, r.d);
    let v = match r.time {
        Some(us) => Value::Timestamp(i64::from(days) * DAY + us),
        None => Value::Date(days),
    };
    Some(Dated::Whole(v, r.cut))
}

/// The zero value `s` writes in any `sql_mode`, and whether more follows it.
pub(crate) fn zero(s: &str) -> Option<(Value<'static>, bool)> {
    match dated(s)? {
        Dated::Zero(v, cut) => Some((v, cut)),
        Dated::Whole(..) => None,
    }
}

/// [`value`], and whether something follows the date.
pub(crate) fn whole(s: &str) -> Option<(Value<'static>, bool)> {
    match dated(s)? {
        Dated::Whole(v, cut) => Some((v, cut)),
        Dated::Zero(v, cut) => crate::zero_dates::readable().then_some((v, cut)),
    }
}

pub(super) fn note_bad_date(text: &str, date: bool) {
    if date {
        crate::mysql_truncation::note_message(alloc::format!(
            "Truncated incorrect date value: '{text}'"
        ));
    } else {
        crate::mysql_truncation::note_datetime(text);
    }
}

// the first nonstandard separator between the year, month and day
pub(super) fn note_delimiter(text: &str) {
    let start = text.len() - text.trim_start().len();
    let mut offset = start;
    for _ in 0..2 {
        let (part, rest) = digits(&text[offset..], usize::MAX);
        offset += part.len();
        let Some(separator) = rest.chars().next().filter(char::is_ascii_punctuation) else {
            break;
        };
        if separator != '-' {
            let row = crate::mysql_truncation::row();
            crate::mysql_truncation::note_warning(
                4095,
                &alloc::format!(
                    "Delimiter '{separator}' in position {offset} in datetime value '{text}' at row {row} is deprecated. Prefer the standard '-'."
                ),
            );
            break;
        }
        offset += 1;
    }
}

pub(super) fn cast_target(target: &CastTarget) -> bool {
    match target {
        CastTarget::Date | CastTarget::Timestamp => true,
        CastTarget::Named(n) => matches!(
            crate::conversions::type_name_to_data_type(n),
            Some(DataType::Date | DataType::Timestamp)
        ),
        _ => false,
    }
}

pub(super) fn cast_string(
    v: Value<'static>,
    target: DataType,
) -> Result<Value<'static>, EvalError> {
    let Value::Text(s) = &v else {
        return Ok(v);
    };
    let date = target == DataType::Date;
    let read = whole(s);
    if read.as_ref().is_none_or(|(_, cut)| *cut) {
        note_bad_date(s, date || read.is_some());
        crate::mysql_truncation::check()?;
    }
    let Some((value, _)) = read else {
        return Ok(Value::Null);
    };
    note_delimiter(s);
    Ok(value)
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

/// Whether the date function `name` warns of a string that is the zero date:
/// it counts from a day. LAST_DAY warns of a column too.
fn counts_days(name: &str) -> bool {
    !matches!(
        name,
        "date"
            | "date_format"
            | "day"
            | "dayofmonth"
            | "last_day"
            | "month"
            | "monthname"
            | "quarter"
            | "year"
    )
}

/// The arguments of the date function `name`, the strings at `positions`
/// read as dates; `None` when there are none.
pub(super) fn arguments(
    name: &str,
    args: &[Value<'_>],
    positions: &[usize],
) -> Result<Option<Arguments>, EvalError> {
    if crate::zero_dates::readable()
        && matches!(name, "addtime" | "subtime")
        && let Some(Value::Text(s)) = args.first()
        && zero(s).is_some()
    {
        note_bad_date(s, true);
        crate::mysql_truncation::check()?;
        return Ok(Some(Arguments::Answer(Value::Null)));
    }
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
            | "to_seconds"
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
            (Some(r), "year" | "month" | "quarter" | "day" | "dayofmonth")
                if crate::zero_dates::readable() && (r.y, r.m, r.d) == (0, 0, 0) =>
            {
                Some(0)
            }
            (Some(r), "year") if r.y > 0 => Some(r.y),
            (Some(r), "month") if r.y > 0 => Some(r.m.cast_signed()),
            (Some(r), "quarter") if r.y > 0 && r.m == 0 => Some(0),
            (Some(r), "day" | "dayofmonth") if r.y > 0 => Some(r.d.cast_signed()),
            _ => None,
        };
        let v = value(s);
        let no_day = v.as_ref().is_some_and(crate::zero_dates::is_zero)
            && counts_days(name)
            && !(name == "timestamp" && args.len() == 1);
        if no_day || r.is_none_or(|r| r.cut) || (v.is_none() && part.is_none()) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn of(s: &str) -> Option<(bool, Value<'static>, bool)> {
        dated(s).map(|d| match d {
            Dated::Zero(v, cut) => (true, v, cut),
            Dated::Whole(v, cut) => (false, v, cut),
        })
    }

    #[test]
    fn one_read_tells_zero_from_whole() {
        assert_eq!(of("0000-00-00"), Some((true, Value::ZeroDate, false)));
        assert_eq!(
            of("00-00-00 00:00:00 x"),
            Some((true, Value::ZeroTimestamp, true))
        );
        assert_eq!(of("0000-00-00 01:00:00"), None);
        assert_eq!(of("2020-00-05"), None);
        assert_eq!(of("2000-00-00"), None);
        let day = super::super::days_from_civil(2020, 1, 2);
        assert_eq!(of("2020-01-02"), Some((false, Value::Date(day), false)));
        assert_eq!(
            of("20200102030405"),
            Some((
                false,
                Value::Timestamp(i64::from(day) * DAY + 11_045_000_000),
                false
            ))
        );
        assert!(zero("2020-01-02x").is_none());
        assert_eq!(whole("2020-01-02x"), Some((Value::Date(day), true)));
    }
}
