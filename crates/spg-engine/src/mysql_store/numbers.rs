//! Numeric columns: a string is the number it starts with, rounded as the
//! column holds it (`'2.5'` is 3 in an INT column, the DOUBLE 2.5 is 2),
//! and a fraction a DECIMAL column cuts is a note.

use alloc::string::{String, ToString};

use spg_storage::{ColumnSchema, DataType, Value};

use super::Write;
use crate::EngineError;

/// A decimal number exactly: its digits, `scale` of them after the point.
struct Decimal {
    neg: bool,
    digits: String,
    scale: i64,
}

impl Decimal {
    /// The number `s` starts with, and what follows it.
    fn read(s: &str) -> Option<(Self, &str)> {
        let s = s.trim_start();
        let (neg, body) = match s.strip_prefix('-') {
            Some(b) => (true, b),
            None => (false, s.strip_prefix('+').unwrap_or(s)),
        };
        let run = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
        let (whole, rest) = body.split_at(run(body));
        let (frac, rest) = rest
            .strip_prefix('.')
            .map_or(("", rest), |f| f.split_at(run(f)));
        let digits = alloc::format!("{whole}{frac}");
        if digits.is_empty() {
            return None;
        }
        let mut read = Self {
            neg,
            digits: String::from(digits.trim_start_matches('0')),
            scale: i64::try_from(frac.len()).unwrap_or(i64::MAX),
        };
        let Some(e) = rest.strip_prefix(['e', 'E']) else {
            return Some((read, rest));
        };
        let sign = usize::from(e.starts_with(['-', '+']));
        let (power, after) = e.split_at(sign + run(&e[sign..]));
        if power.len() == sign {
            return Some((read, rest));
        }
        // past any type's range either way
        let power = power
            .parse()
            .unwrap_or(if power.starts_with('-') { -9999 } else { 9999 });
        read.scale = read.scale.saturating_sub(power);
        Some((read, after))
    }

    /// The number as an integer of `1/10^scale`, half away from zero, and
    /// whether digits were cut; `None` past 38 digits.
    fn at(&self, scale: i64) -> Option<(i128, bool)> {
        let shift = scale.saturating_sub(self.scale);
        let len = i64::try_from(self.digits.len()).unwrap_or(i64::MAX);
        let sign = if self.neg { -1 } else { 1 };
        if len == 0 || len.saturating_add(shift) < 0 {
            return Some((0, len > 0));
        }
        if len.saturating_add(shift) > 38 {
            return None;
        }
        let (kept, cut) = self.digits.split_at((len + shift.min(0)) as usize);
        let n: i128 = if kept.is_empty() {
            0
        } else {
            kept.parse().ok()?
        };
        let n = n.checked_mul(10i128.checked_pow(shift.max(0) as u32)?)?;
        let up = i128::from(cut.as_bytes().first().is_some_and(|d| *d >= b'5'));
        Some((sign * (n + up), cut.bytes().any(|d| d != b'0')))
    }
}

pub(super) fn number(
    v: Value<'static>,
    col: &ColumnSchema,
    w: &mut Write<'_>,
) -> Result<Value<'static>, EngineError> {
    let bounds = crate::conversions::column_int_bounds(col);
    let shown = match &v {
        Value::Text(s) => s.to_string(),
        Value::Float(x) if bounds.is_some() => {
            let n = x.round_ties_even();
            return within(col, bounds, (n as i128, false), n.abs() < 1e30, w);
        }
        // a FLOAT is read as the DOUBLE it equals
        Value::Real(x) if matches!(col.ty, DataType::Float | DataType::Numeric { .. }) => {
            return number(Value::Float(f64::from(*x)), col, w);
        }
        Value::Float(_) | Value::Real(_) | Value::Numeric { .. } if bounds.is_none() => {
            crate::eval::value_to_text(&v)
        }
        Value::SmallInt(n) if *n < 0 && bounds.is_none() => n.to_string(),
        Value::Int(n) if *n < 0 && bounds.is_none() => n.to_string(),
        Value::BigInt(n) if *n < 0 && bounds.is_none() => n.to_string(),
        // a negative fraction is out of range before it is rounded to 0
        Value::Numeric { scaled, .. } if *scaled < 0 && col.is_unsigned => {
            return w.out_of_range(col, Value::BigInt(0));
        }
        _ => return Ok(v),
    };
    let Some((read, rest)) = Decimal::read(&shown) else {
        return incorrect(&shown, col, Value::BigInt(0), w);
    };
    let cut = !rest.trim_end().is_empty();
    let negative = read.neg && !read.digits.is_empty();
    if let Some((lo, _)) = bounds {
        let n = read.at(0);
        let fits = n.is_some() && !(negative && lo == 0);
        let over = if read.neg { i128::MIN } else { i128::MAX };
        return within(col, bounds, (n.map_or(over, |n| n.0), cut), fits, w);
    }
    if negative && col.is_unsigned {
        return w.out_of_range(col, Value::BigInt(0));
    }
    if let DataType::Numeric { precision, scale } = col.ty
        && precision != 0
    {
        return decimal(&read, &shown, cut, (precision, scale), col, w);
    }
    float(&shown[..shown.len() - rest.len()], &shown, cut, col, w)
}

/// `n`, or the bound of an integer column it is past.
fn within(
    col: &ColumnSchema,
    bounds: Option<(i128, i128)>,
    (n, cut): (i128, bool),
    fits: bool,
    w: &mut Write<'_>,
) -> Result<Value<'static>, EngineError> {
    let (lo, hi) = bounds.unwrap_or((i128::MIN, i128::MAX));
    let held = |n: i128| i64::try_from(n).map_or_else(|_| Value::numeric(n, 0), Value::BigInt);
    if !fits || n < lo || n > hi {
        return w.out_of_range(col, held(n.clamp(lo, hi)));
    }
    if cut {
        return w.truncated(col, held(n));
    }
    Ok(held(n))
}

fn decimal(
    read: &Decimal,
    shown: &str,
    cut: bool,
    (precision, scale): (u16, i16),
    col: &ColumnSchema,
    w: &mut Write<'_>,
) -> Result<Value<'static>, EngineError> {
    let limit = 10i128
        .checked_pow(u32::from(precision))
        .map_or(i128::MAX, |p| p - 1);
    let at = u16::try_from(scale).unwrap_or(0);
    // a string past a DOUBLE is no decimal to a strict session
    if !w.bend && read.scale < -308 {
        return incorrect(shown, col, Value::BigInt(0), w);
    }
    let Some((n, rounded)) = read.at(i64::from(scale)).filter(|(n, _)| n.abs() <= limit) else {
        let bound = if read.neg { -limit } else { limit };
        return w.out_of_range(col, Value::numeric(bound, at));
    };
    let stored = Value::numeric(n, at);
    if cut && !w.bend {
        return incorrect(shown, col, stored, w);
    }
    // a note for the fraction, and one for what follows the number
    for _ in 0..u8::from(rounded) + u8::from(cut) {
        let (name, row) = (&col.name, w.row);
        w.warnings.push(crate::MysqlWarning {
            level: "Note",
            code: 1265,
            message: alloc::format!("Data truncated for column '{name}' at row {row}"),
        });
    }
    Ok(stored)
}

fn float(
    number: &str,
    shown: &str,
    cut: bool,
    col: &ColumnSchema,
    w: &mut Write<'_>,
) -> Result<Value<'static>, EngineError> {
    let x: f64 = number.trim().parse().unwrap_or(0.0);
    let max = match col.ty {
        DataType::Real => f64::from(f32::MAX),
        DataType::Float => f64::MAX,
        _ => return Ok(Value::text(String::from(number))),
    };
    if x.abs() > max {
        return w.out_of_range(col, Value::Float(max.copysign(x)));
    }
    if cut {
        return incorrect(shown, col, Value::Float(x), w);
    }
    Ok(Value::Float(x))
}

/// `Incorrect integer value: 'x' for column 'i' at row 1`.
fn incorrect(
    shown: &str,
    col: &ColumnSchema,
    bent: Value<'static>,
    w: &mut Write<'_>,
) -> Result<Value<'static>, EngineError> {
    let noun = match col.ty {
        _ if crate::conversions::column_int_bounds(col).is_some() => "integer",
        DataType::Real => "FLOAT",
        DataType::Float => "DOUBLE",
        _ => "decimal",
    };
    let (name, row) = (&col.name, w.row);
    let message =
        alloc::format!("Incorrect {noun} value: '{shown}' for column '{name}' at row {row}");
    w.bent(1366, message, bent)
}
