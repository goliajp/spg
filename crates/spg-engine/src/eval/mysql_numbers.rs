//! How MySQL reads a string as a number: its leading number, and whether
//! anything but spaces followed it (which MySQL reports as truncation).

use alloc::string::String;

use spg_sql::ast::CastTarget;
use spg_storage::Value;

use super::{EvalError, apply_unary};

/// A string as MySQL reads it in numeric position: an exact integer when
/// the leading number is one, otherwise a double.
#[inline(never)]
pub(crate) fn mysql_number_of(s: &str) -> Value<'static> {
    let (n, truncated) = mysql_number_prefix(s);
    if truncated {
        crate::mysql_truncation::note(s);
    }
    if n.fract() == 0.0 && n.abs() < 9.007_199_254_740_992e15 {
        #[allow(clippy::cast_possible_truncation)]
        Value::BigInt(n as i64)
    } else {
        Value::Float(n)
    }
}

/// MySQL's ROUND and TRUNCATE of an exact number keep at most its own decimals: `round(7, 1)` is
/// 7 and `round(1.50, 3)` 1.50, where PostgreSQL pads to the scale asked for (7.0, 1.500).
#[inline(never)]
pub(crate) fn exact_rounding(name: &str, args: &[Value<'_>], v: Value<'static>) -> Value<'static> {
    let own = match args.first() {
        Some(Value::SmallInt(_) | Value::Int(_) | Value::BigInt(_)) => 0,
        Some(Value::Numeric { scale, .. }) => *scale,
        _ => return v,
    };
    match v {
        Value::Numeric {
            scaled,
            scale,
            kind,
        } if scale > own && matches!(name, "round" | "truncate") => {
            // the digits dropped are the zeros the scale padded with
            let pad = 10_i128.pow(u32::from(scale - own));
            Value::Numeric {
                scaled: scaled / pad,
                scale: own,
                kind,
            }
        }
        v => v,
    }
}

/// A string as MySQL reads it where a math function takes a double, noting what it dropped.
#[inline(never)]
pub(crate) fn mysql_double_of(s: &str) -> f64 {
    let (n, truncated) = mysql_number_prefix(s);
    if truncated {
        crate::mysql_truncation::note(s);
    }
    n
}

/// The leading numeric prefix of a string, MySQL-style: `'1abc'` is 1, `'abc'` and `''` are 0.
#[inline(never)]
pub(crate) fn mysql_leading_number(s: &str) -> f64 {
    mysql_number_prefix(s).0
}

/// [`mysql_leading_number`], and whether anything but spaces followed it.
pub(crate) fn mysql_number_prefix(s: &str) -> (f64, bool) {
    let (text, truncated) = leading_number_text(s);
    let (n, beyond) = double_of(text);
    (n, truncated || beyond)
}

/// A leading number as a DOUBLE: one past its range is its largest, which is
/// truncation too (`'-1e400'` is -1.7976931348623157e308).
fn double_of(text: &str) -> (f64, bool) {
    let n = text.parse::<f64>().unwrap_or(0.0);
    (n.clamp(f64::MIN, f64::MAX), n.is_infinite())
}

/// A string MySQL casts to DOUBLE (`decimal` false) or DECIMAL: its leading
/// number, as a double or as the text a DECIMAL reads, noting under the
/// type's name what was dropped. An empty string is a DECIMAL's truncation.
#[inline(never)]
pub(crate) fn mysql_cast_text(s: &str, decimal: bool) -> Value<'static> {
    let (text, truncated) = leading_number_text(s);
    if decimal {
        if truncated || text.is_empty() {
            crate::mysql_truncation::note_message(alloc::format!(
                "Truncated incorrect DECIMAL value: '{s}'"
            ));
        }
        return Value::text(if text.is_empty() { "0" } else { text });
    }
    let (n, beyond) = double_of(text);
    if truncated || beyond {
        crate::mysql_truncation::note(s);
    }
    Value::Float(n)
}

/// A string MySQL casts to SIGNED or UNSIGNED: its leading integer, with no
/// point or exponent (`'2.7'` is 2, `'1e3'` 1), noting what was dropped.
#[inline(never)]
pub(crate) fn mysql_cast_integer_text(s: &str, unsigned: bool) -> Result<i128, EvalError> {
    if !unsigned {
        return mysql_cast_signed_text(s);
    }
    let text = s.trim_start();
    let (digits, suffix) = integer_prefix(text);
    if digits.is_empty() || !suffix.trim_end().is_empty() {
        note_integer_truncation(s);
    }
    let n: i128 = digits[..digits.len().min(20)].parse().unwrap_or(0);
    crate::mysql_truncation::check()?;
    if !text.starts_with('-') {
        return Ok(n);
    }
    if n != 0 {
        let to = "Cast to unsigned converted negative integer to its positive complement";
        crate::mysql_truncation::note_warning(1105, to);
    }
    Ok(-n)
}

fn integer_prefix(text: &str) -> (&str, &str) {
    let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
    let suffix = unsigned.trim_start_matches(|c: char| c.is_ascii_digit());
    unsigned.split_at(unsigned.len() - suffix.len())
}

fn mysql_cast_signed_text(s: &str) -> Result<i128, EvalError> {
    // The integer reader accepts space and tab before the sign. The
    // truncation check accepts the full ASCII whitespace set after the digits.
    let text = s.trim_start_matches([' ', '\t']);
    let negative = text.starts_with('-');
    let (digits, suffix) = integer_prefix(text);
    let magnitude = digits.parse::<u64>().ok();
    let limit = if negative {
        i64::MIN.unsigned_abs()
    } else {
        u64::MAX
    };
    let in_range = magnitude.filter(|&n| n <= limit);
    if in_range.is_none()
        || !suffix
            .trim_end_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c'])
            .is_empty()
    {
        note_integer_truncation(s);
    }
    crate::mysql_truncation::check()?;
    let n = in_range.unwrap_or(if digits.is_empty() { 0 } else { limit });
    if negative {
        return Ok(-i128::from(n));
    }
    let signed = n.cast_signed();
    if signed < 0 && in_range.is_some() {
        let to =
            "Cast to signed converted positive out-of-range integer to its negative complement";
        crate::mysql_truncation::note_warning(1105, to);
    }
    Ok(i128::from(signed))
}

fn note_integer_truncation(s: &str) {
    crate::mysql_truncation::note_message(alloc::format!(
        "Truncated incorrect INTEGER value: '{s}'"
    ));
}

/// A string MySQL casts to `target` when that is DOUBLE or DECIMAL: what
/// the cast reads in its place.
#[inline(never)]
pub(crate) fn mysql_number_cast(
    s: &str,
    target: &CastTarget,
) -> Result<Option<Value<'static>>, EvalError> {
    if matches!(target, CastTarget::Named(n) if n == crate::mysql_number_reads::QUIET_DOUBLE) {
        return Ok(Some(Value::Float(mysql_leading_number(s))));
    }
    let decimal = match target {
        CastTarget::Float => false,
        t if is_decimal(t) => true,
        CastTarget::Named(n) => match type_word(n).as_str() {
            "real" | "float8" | "float4" => false,
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    let v = mysql_cast_text(s, decimal);
    crate::mysql_truncation::check()?;
    Ok(Some(v))
}

fn type_word(written: &str) -> String {
    let word = written.split('(').next().unwrap_or("");
    word.trim().to_ascii_lowercase()
}

pub(crate) fn is_decimal(target: &CastTarget) -> bool {
    matches!(target, CastTarget::Named(n)
        if matches!(type_word(n).as_str(), "decimal" | "numeric" | "dec" | "fixed"))
}

/// The leading number of a string as written, `""` when it has none, and
/// whether anything but spaces followed it.
fn leading_number_text(s: &str) -> (&str, bool) {
    let t = s.trim_start();
    let whole = t.trim_end();
    let mut end = 0usize;
    let mut seen_dot = false;
    let mut seen_digit = false;
    // the exponent counts (MariaDB: `'1e3'` 1000, `'1.5e2'` 150), a bare trailing `e` not (`'1e'` 1)
    let mut seen_exp = false;
    let mut exp_at = 0usize;
    for (i, c) in t.char_indices() {
        match c {
            '-' | '+' if i == 0 => {}
            '-' | '+' if seen_exp && i == exp_at + 1 => {}
            '0'..='9' => seen_digit = true,
            '.' if !seen_dot && !seen_exp => seen_dot = true,
            'e' | 'E' if seen_digit && !seen_exp => {
                seen_exp = true;
                exp_at = i;
            }
            _ => break,
        }
        end = i + c.len_utf8();
    }
    if !seen_digit {
        return ("", !whole.is_empty());
    }
    // Trim an exponent that never got its digits.
    let mut text = &t[..end];
    while !text.is_empty() && text.parse::<f64>().is_err() {
        text = &text[..text.len() - 1];
    }
    (text, text.len() < whole.len())
}

/// `-'5'` in the MySQL dialect. Out-of-line for the same frame reason.
#[inline(never)]
pub(super) fn mysql_negate_text(
    op: spg_sql::ast::UnOp,
    v: &Value<'static>,
) -> Option<Result<Value<'static>, EvalError>> {
    match v {
        Value::Text(t) => Some(apply_unary(op, mysql_number_of(t))),
        // an integer's negation is a BIGINT, so `-i` at INT's minimum fits
        Value::SmallInt(n) => Some(Ok(Value::BigInt(-i64::from(*n)))),
        Value::Int(n) => Some(Ok(Value::BigInt(-i64::from(*n)))),
        _ => None,
    }
}

/// A numeric zero: `x % 0` and `MOD(x, 0)` are NULL in MySQL.
pub(crate) fn value_is_zero(v: &Value<'_>) -> bool {
    match v {
        Value::SmallInt(n) => *n == 0,
        Value::Int(n) => *n == 0,
        Value::BigInt(n) => *n == 0,
        Value::Float(x) => *x == 0.0,
        Value::Real(x) => *x == 0.0,
        Value::Numeric { scaled, .. } => *scaled == 0,
        Value::NumericBig(decimal) => decimal.is_zero(),
        _ => false,
    }
}
