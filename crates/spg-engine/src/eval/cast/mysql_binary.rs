use alloc::string::String;
use spg_storage::Value;

use crate::eval::{EvalError, value_to_text};

pub(super) fn cast(value: Value<'static>, name: &str) -> Result<Value<'static>, EvalError> {
    let limit: Option<usize> = name
        .split_once('(')
        .and_then(|(_, rest)| rest.trim_end_matches(')').trim().parse().ok());
    // unbounded BINARY still produced text from non-byte operands in 9.1.0
    // historical regexp operators passed that text to the PostgreSQL matcher
    if limit.is_none() && crate::replay_mode::older_release() {
        return Ok(match value {
            Value::Null | Value::Bytes(_) | Value::Text(_) => value,
            other => Value::text(value_to_text(&other)),
        });
    }
    let mut bytes = match value {
        Value::Null => return Ok(Value::Null),
        Value::Bytes(bytes) => bytes.into_owned(),
        other => value_to_text(&other).into_bytes(),
    };
    if let Some(n) = limit {
        if bytes.len() > n {
            crate::mysql_bad_string::note_cut("BINARY", n, &String::from_utf8_lossy(&bytes))?;
        }
        bytes.resize(n, 0);
    }
    Ok(Value::bytes(bytes))
}
