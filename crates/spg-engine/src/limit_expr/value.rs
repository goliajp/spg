//! An evaluated row count as a number of rows.

use alloc::string::String;

use spg_sql::ast::LimitExpr;
use spg_storage::Value;

use crate::EngineError;

/// `v` as the count of `label`; NULL is none.
pub(super) fn count_of(v: &Value<'_>, label: &str) -> Result<Option<LimitExpr>, EngineError> {
    match row_count_of(v, label)? {
        Some(n) if n < 0 => Err(EngineError::Unsupported(alloc::format!(
            "{label} must not be negative"
        ))),
        // a count 9.1.0 held in 32 bits
        Some(n) if n > i128::from(u32::MAX) && crate::replay_mode::older_release() => Err(
            EngineError::Unsupported(alloc::format!("{label} value too large: {n}")),
        ),
        n => Ok(n.map(LimitExpr::of)),
    }
}

/// PG coerces the row count to bigint. `None` = NULL = no limit.
/// Mirrors the rules the parser's constant folder applies, including
/// the wording, so a folded `LIMIT 2.5` and an evaluated
/// `LIMIT (SELECT 2.5)` answer the same way.
fn row_count_of(v: &Value<'_>, label: &str) -> Result<Option<i128>, EngineError> {
    let n = match v {
        Value::Null => return Ok(None),
        Value::SmallInt(x) => i128::from(*x),
        Value::Int(x) => i128::from(*x),
        Value::BigInt(x) => i128::from(*x),
        // Half away from zero — PG's numeric→bigint cast, which is what
        // makes `LIMIT 2.5` keep three rows and `LIMIT 2.4` keep two.
        Value::Real(x) => round_half_away(f64::from(*x)),
        Value::Float(x) => round_half_away(*x),
        Value::Numeric { .. } | Value::NumericBig { .. } => {
            let text = crate::eval::value_to_text(v);
            round_decimal_text(&text)
        }
        // PG coerces a string by its CONTENT and fails on the value.
        Value::Text(t) => {
            let t = t.trim();
            match t.parse::<i64>() {
                Ok(n) => i128::from(n),
                Err(_) => {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "invalid input syntax for type bigint: \"{t}\""
                    )));
                }
            }
        }
        other => return Err(not_bigint(label, &pg_type_name(other))),
    };
    Ok(Some(n))
}

pub(super) fn not_bigint(label: &str, ty: &str) -> EngineError {
    EngineError::Unsupported(alloc::format!(
        "argument of {label} must be type bigint, not type {ty}"
    ))
}

fn round_half_away(x: f64) -> i128 {
    // `f64::round` is already half-away-from-zero.
    let r = x.round();
    if r.is_finite() { r as i128 } else { 0 }
}

/// Round a decimal rendered as text half away from zero, without going
/// through a float (the value may hold more digits than f64 can carry).
fn round_decimal_text(text: &str) -> i128 {
    let (int_part, frac) = text.split_once('.').unwrap_or((text, ""));
    let base: i128 = int_part.parse().unwrap_or(0);
    let round_up = frac.as_bytes().first().is_some_and(|b| *b >= b'5');
    if !round_up {
        return base;
    }
    if text.starts_with('-') {
        base - 1
    } else {
        base + 1
    }
}

fn pg_type_name(v: &Value<'_>) -> String {
    match v {
        Value::Bool(_) => String::from("boolean"),
        Value::Date(_) => String::from("date"),
        Value::Timestamp(_) => String::from("timestamp without time zone"),
        _ => String::from("record"),
    }
}
