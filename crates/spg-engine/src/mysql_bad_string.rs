//! Strings a MySQL character type cannot take whole, measured on MySQL 9.7.
//! Bytes given to a character column that are no UTF-8 are error 1366 in a
//! strict session, else what precedes the first bad byte is stored, with the
//! same words as a warning; cast to a character type they are NULL. What a
//! cast to `CHAR(n)` or `BINARY(n)` cuts is 1292.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::CastTarget;
use spg_storage::{ColumnSchema, DataType, Value};

use crate::eval::EvalError;
use crate::mysql_number_reads::BYTES_SHOWN;

/// `v`'s bytes and how many of them, from the first, are UTF-8.
fn split<'a>(v: &'a Value<'_>, col: &ColumnSchema) -> Option<(&'a str, &'a [u8])> {
    let (Value::Bytes(b), DataType::Text | DataType::Varchar(_) | DataType::Char(_)) = (v, col.ty)
    else {
        return None;
    };
    let chunk = b.utf8_chunks().next()?;
    Some((chunk.valid(), &b[chunk.valid().len()..])).filter(|(_, bad)| !bad.is_empty())
}

/// What a non-strict session stores of `v`.
pub(crate) fn kept(v: &Value<'_>, col: &ColumnSchema) -> Option<Value<'static>> {
    split(v, col).map(|(good, _)| Value::text(String::from(good)))
}

/// `bytes` as they are shown: a control character, and one past ASCII, as `\xC8`.
fn shown(bytes: &[u8]) -> String {
    let mut out = String::new();
    for b in bytes {
        if (b' '..=0x7f).contains(b) {
            out.push(char::from(*b));
        } else {
            out.push_str(&format!("\\x{b:02X}"));
        }
    }
    out
}

/// MySQL names the first six bytes from the bad one on.
pub(crate) fn message(v: &Value<'_>, col: &ColumnSchema, row: usize) -> Option<String> {
    let (_, bad) = split(v, col)?;
    Some(format!(
        "Incorrect string value: '{}{}' for column '{}' at row {row}",
        shown(&bad[..bad.len().min(6)]),
        if bad.len() > 6 { "..." } else { "" },
        col.name
    ))
}

fn temporal(target: &CastTarget) -> bool {
    match target {
        CastTarget::Date | CastTarget::Timestamp | CastTarget::Timestamptz => true,
        CastTarget::Named(n) => ["date", "time", "year"].iter().any(|t| n.starts_with(t)),
        _ => false,
    }
}

/// A binary string cast to a character type: its UTF-8 characters, or NULL with warning 1300,
/// which names the first three bytes from the bad one on. A date or time reads it as it is shown,
/// and a hexadecimal literal read as a truth value is the number it answers.
pub(crate) fn cast(b: &[u8], target: &CastTarget) -> Result<Option<Value<'static>>, EvalError> {
    if let Some(v) = crate::mysql_number_reads::hex_truths::read(b, target)? {
        return Ok(Some(v));
    }
    if temporal(target) || matches!(target, CastTarget::Named(n) if n == BYTES_SHOWN) {
        return Ok(Some(Value::text(shown(b))));
    }
    if !crate::eval::cast::cast_reads_bytes_as_characters(target) {
        return Ok(None);
    }
    let e = match core::str::from_utf8(b) {
        Ok(s) => return Ok(Some(Value::text(String::from(s)))),
        Err(e) => e,
    };
    let mut bad = String::new();
    for b in b[e.valid_up_to()..].iter().take(3) {
        bad.push_str(&format!("{b:02X}"));
    }
    crate::mysql_truncation::note_warning(
        1300,
        &format!("Invalid utf8mb4 character string: '{bad}'"),
    );
    Ok(Some(Value::Null))
}

/// `v` cast to `CHAR(n)`, cut to `n` characters when it is longer.
pub(crate) fn cut(v: Value<'static>, target: &str) -> Result<Value<'static>, EvalError> {
    let Some(n) = target
        .strip_suffix(')')
        .and_then(|t| t.split_once('('))
        .filter(|(name, _)| name.trim() == "char")
        .and_then(|(_, n)| n.trim().parse::<usize>().ok())
    else {
        return Ok(v);
    };
    if v.is_null() {
        return Ok(v);
    }
    let text = crate::eval::value_to_text(&v);
    let Some((end, _)) = text.char_indices().nth(n) else {
        return Ok(v);
    };
    // the length MySQL names is in bytes
    note_cut("CHAR", end, &text)?;
    Ok(Value::text(String::from(&text[..end])))
}

/// A cast to `name(n)` cut `text`.
pub(crate) fn note_cut(name: &str, n: usize, text: &str) -> Result<(), EvalError> {
    crate::mysql_truncation::note_message(format!(
        "Truncated incorrect {name}({n}) value: '{text}'"
    ));
    crate::mysql_truncation::check()
}
