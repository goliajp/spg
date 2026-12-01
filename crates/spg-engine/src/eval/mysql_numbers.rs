//! How MySQL reads a string as a number: its leading number, and whether
//! anything but spaces followed it (which MySQL reports as truncation).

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
fn mysql_number_prefix(s: &str) -> (f64, bool) {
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
        return (0.0, !whole.is_empty());
    }
    // Trim an exponent that never got its digits.
    let mut text = &t[..end];
    while !text.is_empty() && text.parse::<f64>().is_err() {
        text = &text[..text.len() - 1];
    }
    (text.parse::<f64>().unwrap_or(0.0), text.len() < whole.len())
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
