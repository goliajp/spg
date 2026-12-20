//! YEAR, DATE and DATETIME columns.

use alloc::string::String;

use spg_storage::{ColumnSchema, DataType, NumericKind, Value};

use super::{Write, text};
use crate::EngineError;
use crate::eval::is_numeric_type;
use crate::eval::mysql_dates::{self, Dated};

const DAY: i64 = 86_400_000_000;

/// A number without its fraction.
pub(super) fn whole_part(v: &Value<'_>) -> Option<i128> {
    match v {
        Value::Real(x) => Some(f64::from(*x) as i128),
        Value::Float(x) => Some(*x as i128),
        Value::Numeric { scaled, scale, .. } => {
            Some(scaled / 10i128.checked_pow(u32::from(*scale))?)
        }
        v => rounded(v),
    }
}

/// A number to the nearest whole one, half away from zero (a DOUBLE's half
/// to even).
pub(super) fn rounded(v: &Value<'_>) -> Option<i128> {
    Some(match v {
        Value::SmallInt(n) => i128::from(*n),
        Value::Int(n) => i128::from(*n),
        Value::BigInt(n) => i128::from(*n),
        Value::Bool(b) => i128::from(*b),
        Value::Real(x) => f64::from(*x).round_ties_even() as i128,
        Value::Float(x) => x.round_ties_even() as i128,
        Value::Numeric {
            scaled,
            scale,
            kind: NumericKind::Finite,
        } => {
            let unit = 10i128.checked_pow(u32::from(*scale))?;
            (scaled + scaled.signum() * (unit / 2)) / unit
        }
        _ => return None,
    })
}

/// The number a string starts with, rounded, and whether more follows it;
/// `None` when it starts with none.
fn leading(s: &str) -> Option<(i128, bool)> {
    let s = s.trim();
    let (neg, body) = s.strip_prefix('-').map_or((false, s), |b| (true, b));
    let end = body
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(body.len());
    let (whole, rest) = body.split_at(end);
    let n: i128 = whole.parse().ok()?;
    let (up, rest) = match rest.strip_prefix('.') {
        Some(f) => (
            f.starts_with(|c: char| ('5'..='9').contains(&c)),
            f.trim_start_matches(|c: char| c.is_ascii_digit()),
        ),
        None => (false, rest),
    };
    let n = n + i128::from(up);
    Some((if neg { -n } else { n }, !rest.is_empty()))
}

/// The year `n` is: 1 to 69 are 2001 to 2069 and 70 to 99 are 1970 to 1999.
fn full(n: i128) -> Option<u16> {
    let n = u16::try_from(n).ok()?;
    match n {
        0 | 1901..=2155 => Some(n),
        1..=69 => Some(2000 + n),
        70..=99 => Some(1900 + n),
        _ => None,
    }
}

/// The year a constant `v` is beside a YEAR; `None` for a number that is
/// none, and for a string that starts with no number.
pub(crate) fn constant_year(v: &Value<'static>) -> Option<Value<'static>> {
    let n = match v {
        Value::Date(d) => i128::from(crate::eval::civil_from_days(*d).0),
        Value::Text(s) => of_string(s)?.0,
        v => rounded(v)?,
    };
    full(n).map(|y| Value::Int(i32::from(y)))
}

/// The number `s` starts with; a 0 not written as a whole year is 2000.
fn of_string(s: &str) -> Option<(i128, bool)> {
    match leading(s)? {
        (0, cut) if s.trim().len() < 4 => Some((2000, cut)),
        read => Some(read),
    }
}

pub(super) fn year(
    v: &Value<'static>,
    col: &ColumnSchema,
    w: &mut Write<'_>,
) -> Result<Value<'static>, EngineError> {
    let zero = || Value::Year(0);
    let (n, cut) = match v {
        Value::Year(_) => return Ok(v.clone()),
        Value::Date(d) => (i128::from(crate::eval::civil_from_days(*d).0), false),
        Value::Text(_) | Value::Bytes(_) => {
            let Value::Text(s) = text(v.clone()) else {
                return w.truncated(col, zero());
            };
            match of_string(&s) {
                Some(read) => read,
                None => {
                    let (name, row) = (&col.name, w.row);
                    let message = alloc::format!(
                        "Incorrect integer value: '{s}' for column '{name}' at row {row}"
                    );
                    return w.bent(1366, message, zero());
                }
            }
        }
        v => match rounded(v).or_else(|| rounded(&super::temporal_number(v.clone()))) {
            Some(n) => (n, false),
            None => return Ok(v.clone()),
        },
    };
    match full(n) {
        None => w.out_of_range(col, zero()),
        Some(y) if cut => w.truncated(col, Value::Year(y)),
        Some(y) => Ok(Value::Year(y)),
    }
}

/// Wall-clock instant `us` as date or datetime column `col` takes it.
fn on_day(us: i64, col: &ColumnSchema) -> Value<'static> {
    match col.ty {
        DataType::Date => Value::Date(i32::try_from(us.div_euclid(DAY)).unwrap_or(0)),
        // the session's zone is read with the text
        DataType::Timestamptz => text(Value::Timestamp(us)),
        _ => Value::Timestamp(us),
    }
}

/// A number's digits with the zeros a date leads with: 101 is 000101.
fn padded(digits: &str) -> String {
    let len = digits.split('.').next().unwrap_or("").len();
    let width = match len {
        0..=6 => 6,
        7 | 8 => 8,
        9..=12 => 12,
        _ => 14,
    };
    let zeros = "0".repeat(width.max(len) - len);
    alloc::format!("{zeros}{digits}")
}

/// The note for the time of day a DATE column leaves of `shown`.
fn time_cut(us: i64, shown: &str, col: &ColumnSchema, w: &mut Write<'_>) {
    if us.rem_euclid(DAY) == 0 {
        return;
    }
    let (name, row) = (&col.name, w.row);
    let (code, message) = if w.bend {
        (
            1265,
            alloc::format!("Data truncated for column '{name}' at row {row}"),
        )
    } else {
        (
            1292,
            alloc::format!("Incorrect date value: '{shown}' for column '{name}' at row {row}"),
        )
    };
    w.warnings.push(crate::MysqlWarning {
        level: "Note",
        code,
        message,
    });
}

/// A number's digits or a string, read as a date. A string no date is read
/// from stays one when it would be bent.
pub(super) fn date(
    v: Value<'static>,
    col: &ColumnSchema,
    w: &mut Write<'_>,
) -> Result<Value<'static>, EngineError> {
    let shown: String = match &v {
        Value::Time(us) => {
            let now = crate::clock::stmt_start_micros().unwrap_or(0);
            let wall = w.zone.and_then(|z| z.utc_to_wall(now)).unwrap_or(now);
            return Ok(on_day(wall.div_euclid(DAY) * DAY + us, col));
        }
        Value::Text(s) => s.as_ref().into(),
        _ if v.data_type().is_some_and(is_numeric_type) => match text(v.clone()) {
            Value::Text(s) => s.into_owned(),
            _ => return Ok(v),
        },
        Value::Timestamp(us) if col.ty == DataType::Date => {
            let (stored, us) = (on_day(*us, col), *us);
            if let Value::Text(shown) = text(v) {
                time_cut(us, &shown, col, w);
            }
            return Ok(stored);
        }
        _ => return Ok(v),
    };
    let only_date = col.ty == DataType::Date;
    let dated = matches!(v, Value::Text(_)).then(|| mysql_dates::dated(&shown));
    let zero = match &dated {
        Some(Some(Dated::Zero(zero, cut))) => Some((zero.clone(), *cut)),
        Some(_) => None,
        None if whole_part(&v) == Some(0) => Some((Value::ZeroDate, false)),
        None => None,
    };
    if let Some((zero, cut)) = zero {
        let readable = crate::zero_dates::readable();
        if (cut || !readable) && !w.bend {
            return Err(rejected_date(col, w, &shown));
        }
        let stored = if only_date {
            Value::ZeroDate
        } else {
            Value::ZeroTimestamp
        };
        return match (cut, readable) {
            (true, _) => w.truncated(col, stored),
            (false, true) => Ok(stored),
            (false, false) => w.out_of_range(col, stored),
        };
    }
    let read = match dated {
        Some(Some(Dated::Whole(d, cut))) => Some((d, cut)),
        Some(_) => None,
        None => mysql_dates::whole(&padded(&shown)),
    };
    let (read, cut) = match read {
        Some((d, cut)) => (Some(d), cut),
        None => (None, false),
    };
    if (read.is_none() || cut) && !w.bend {
        return Err(rejected_date(col, w, &shown));
    }
    let Some(read) = read else {
        return Ok(v);
    };
    let stored = match read {
        Value::Timestamp(us) => {
            if only_date && !cut {
                time_cut(us, &shown, col, w);
            }
            on_day(us, col)
        }
        Value::Date(d) => on_day(i64::from(d) * DAY, col),
        _ => return Ok(v),
    };
    if cut {
        return w.truncated(col, stored);
    }
    Ok(stored)
}

fn rejected_date(col: &ColumnSchema, w: &mut Write<'_>, shown: &str) -> EngineError {
    let is_date = col.ty == DataType::Date;
    let kind = if is_date { "date" } else { "datetime" };
    let (name, row) = (&col.name, w.row);
    let message =
        alloc::format!("Incorrect {kind} value: '{shown}' for column '{name}' at row {row}");
    if is_date && matches!(w.date_errors, super::DateErrors::Ordered) {
        w.warnings.push(crate::MysqlWarning {
            level: "Error",
            code: 1292,
            message: message.clone(),
        });
    }
    EngineError::Unsupported(message)
}
