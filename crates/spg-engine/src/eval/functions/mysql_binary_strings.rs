//! MySQL's string functions over a binary string: a call with one binary
//! argument works on bytes and answers a binary string, where `concat('a',
//! x'62')` was the text `a\x62`, and stored so. Each argument is given to
//! the text function with a character for each of its bytes, so the
//! function counts and cuts bytes, and the text it answers is the bytes back.
//! Measured on MySQL 9.7.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

use crate::eval::EvalError;

/// The functions whose result or count is their string arguments' bytes.
const NAMES: &[&str] = &[
    "char_length",
    "character_length",
    "concat",
    "concat_ws",
    "elt",
    "field",
    "find_in_set",
    "insert",
    "instr",
    "left",
    "locate",
    "lpad",
    "ltrim",
    "mid",
    "position",
    "repeat",
    "replace",
    "reverse",
    "right",
    "rpad",
    "rtrim",
    "strcmp",
    "substr",
    "substring",
    "substring_index",
    "trim",
];

/// The functions that answer a binary string whatever their arguments are.
pub(crate) const MADE: &[&str] = &["char", "from_base64", "unhex"];

/// The functions that read a string as a date or time.
const DATES: &[&str] = &[
    "adddate",
    "addtime",
    "convert_tz",
    "date",
    "date_add",
    "date_format",
    "date_sub",
    "datediff",
    "day",
    "dayname",
    "dayofmonth",
    "dayofweek",
    "dayofyear",
    "hour",
    "last_day",
    "microsecond",
    "minute",
    "month",
    "monthname",
    "quarter",
    "second",
    "str_to_date",
    "subdate",
    "subtime",
    "time",
    "time_format",
    "time_to_sec",
    "timediff",
    "timestamp",
    "timestampadd",
    "timestampdiff",
    "to_days",
    "to_seconds",
    "unix_timestamp",
    "week",
    "weekday",
    "weekofyear",
    "year",
    "yearweek",
];

/// Whether `name` is a string function that works on bytes.
pub(crate) fn is_one(name: &str) -> bool {
    NAMES.contains(&name)
}

/// Whether `name` is one of those that answers a string, not a count.
pub(crate) fn answers_strings(name: &str) -> bool {
    let counts = [
        "char_length",
        "character_length",
        "field",
        "find_in_set",
        "instr",
        "locate",
        "position",
        "strcmp",
    ];
    matches!(name, "lcase" | "lower" | "ucase" | "upper") || is_one(name) && !counts.contains(&name)
}

/// The arguments of a date function given a binary string, as characters.
pub(super) fn date_arguments(name: &str, args: &[Value<'_>]) -> Option<Vec<Value<'static>>> {
    if !args.iter().any(|a| matches!(a, Value::Bytes(_))) || !DATES.contains(&name) {
        return None;
    }
    Some(
        args.iter()
            .map(|a| match a {
                Value::Bytes(b) => Value::text(String::from_utf8_lossy(b).into_owned()),
                other => other.clone().into_owned(),
            })
            .collect(),
    )
}

/// A match over two binary strings compares bytes; over one, it is error
/// 3995. The match type after them is kept.
pub(crate) fn regexp_arguments(args: &[Value<'_>]) -> Result<Vec<Value<'static>>, EvalError> {
    let charset = |v: &Value<'_>| match v {
        Value::Bytes(_) => "binary",
        _ => "utf8mb4_0900_ai_ci",
    };
    if let [a, b, ..] = args
        && charset(a) != charset(b)
        && !a.is_null()
        && !b.is_null()
    {
        return Err(EvalError::TypeMismatch {
            detail: alloc::format!(
                "Character set '{}' cannot be used in conjunction with '{}' in call to regexp_like.",
                charset(a),
                charset(b)
            ),
        });
    }
    Ok(args
        .iter()
        .map(|a| match a {
            Value::Bytes(b) => Value::text(b.iter().map(|b| char::from(*b)).collect::<String>()),
            other => other.clone().into_owned(),
        })
        .collect())
}

/// The arguments of a call over a binary string, a character for a byte.
pub(super) fn arguments(name: &str, args: &[Value<'_>]) -> Option<Vec<Value<'static>>> {
    if !args.iter().any(|a| matches!(a, Value::Bytes(_))) || !NAMES.contains(&name) {
        return None;
    }
    let chars = |b: &[u8]| Value::text(b.iter().map(|b| char::from(*b)).collect::<String>());
    Some(
        args.iter()
            .map(|a| match a {
                Value::Bytes(b) => chars(b),
                Value::Text(t) => chars(t.as_bytes()),
                other => other.clone().into_owned(),
            })
            .collect(),
    )
}

/// A binary string has no letters to fold: UPPER and LOWER answer it as is.
pub(super) fn folds_nothing(name: &str, args: &[Value<'_>]) -> bool {
    matches!(name, "lcase" | "lower" | "ucase" | "upper") && matches!(args, [Value::Bytes(_)])
}

/// The call's answer, its characters' bytes.
pub(super) fn answer(v: Value<'static>) -> Value<'static> {
    match v {
        Value::Text(t) => Value::bytes(t.chars().map(|c| c as u8).collect::<Vec<u8>>()),
        other => other,
    }
}

/// `CHAR(n, …)`: the bytes of each number, no leading zero byte, as a
/// binary string. A NULL is skipped, a string is read as its leading
/// integer, a number past BIGINT is all ones.
pub(super) fn char(args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    let mut out: Vec<u8> = Vec::new();
    for a in args {
        #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
        let n = match a {
            Value::Null => continue,
            Value::Bool(b) => i64::from(*b),
            Value::SmallInt(x) => i64::from(*x),
            Value::Int(x) => i64::from(*x),
            Value::BigInt(x) => *x,
            Value::Float(x) => x.round_ties_even() as i64,
            Value::Real(x) => f64::from(*x).round_ties_even() as i64,
            Value::Numeric { scaled, scale, .. } => {
                (*scaled as f64 / 10f64.powi(i32::from(*scale))).round() as i64
            }
            Value::Bytes(b) => b.iter().fold(0, |n, b| (n << 8) | i64::from(*b)),
            other => {
                let mut text = crate::eval::value_to_text(other);
                // a date or time is its digits' number
                if !matches!(other, Value::Text(_)) {
                    text.retain(|c| c.is_ascii_digit());
                }
                crate::eval::mysql_cast_integer_text(&text, false)? as i64
            }
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let be = (n as u32).to_be_bytes();
        let start = be.iter().position(|b| *b != 0).unwrap_or(3);
        out.extend_from_slice(&be[start..]);
    }
    Ok(Value::bytes(out))
}
