//! The `json` (not `jsonb`) set-returning functions hand back each element
//! and member value exactly as the source wrote it: whitespace, escapes and
//! number spelling stay, and every duplicate key is a row of its own.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::{decode_string_token, scan_string, scan_value, skip_ws_at, string_token_verbatim};

/// One value's source slice, as `json_*` returns it, or as `json_*_text`
/// does: a string unescaped and a JSON `null` as SQL NULL.
fn render(slice: &str, as_text: bool) -> Option<String> {
    if !as_text {
        return Some(slice.to_string());
    }
    match slice.as_bytes().first() {
        Some(b'n') if slice == "null" => None,
        Some(b'"') => string_token_verbatim(slice)
            .map(ToString::to_string)
            .or_else(|| decode_string_token(slice)),
        _ => Some(slice.to_string()),
    }
}

/// The elements of the array `src` encodes, `None` when it is not one.
pub(super) fn elements(src: &str, as_text: bool) -> Option<Vec<Option<String>>> {
    let b = src.as_bytes();
    let mut i = skip_ws_at(b, 0);
    if b.get(i) != Some(&b'[') {
        return None;
    }
    let mut out = Vec::new();
    i = skip_ws_at(b, i + 1);
    if b.get(i) == Some(&b']') {
        return Some(out);
    }
    loop {
        let end = scan_value(b, i)?;
        out.push(render(src.get(i..end)?, as_text));
        i = skip_ws_at(b, end);
        match b.get(i)? {
            b',' => i = skip_ws_at(b, i + 1),
            b']' => return Some(out),
            _ => return None,
        }
    }
}

/// The members of the object `src` encodes, in source order, `None` when it
/// is not one.
pub(super) fn members(src: &str, as_text: bool) -> Option<Vec<(String, Option<String>)>> {
    let b = src.as_bytes();
    let mut i = skip_ws_at(b, 0);
    if b.get(i) != Some(&b'{') {
        return None;
    }
    let mut out = Vec::new();
    i = skip_ws_at(b, i + 1);
    if b.get(i) == Some(&b'}') {
        return Some(out);
    }
    loop {
        let key_end = scan_string(b, i)?;
        let key = decode_string_token(src.get(i..key_end)?)?;
        i = skip_ws_at(b, key_end);
        if b.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws_at(b, i + 1);
        let end = scan_value(b, i)?;
        out.push((key, render(src.get(i..end)?, as_text)));
        i = skip_ws_at(b, end);
        match b.get(i)? {
            b',' => i = skip_ws_at(b, i + 1),
            b'}' => return Some(out),
            _ => return None,
        }
    }
}
