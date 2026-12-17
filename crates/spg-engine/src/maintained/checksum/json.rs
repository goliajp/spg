//! A JSON document as MySQL keeps and prints it: an object's keys by
//! length and then by bytes, the last value of a repeated one, and a
//! number with a point or an exponent as a double.

use alloc::string::String;
use alloc::vec::Vec;

use crate::json::{JsonValue, parse};

pub(super) fn text(document: &str) -> Option<String> {
    let mut out = String::with_capacity(document.len());
    write(&parse(document).ok()?, &mut out)?;
    Some(out)
}

fn write(v: &JsonValue, out: &mut String) -> Option<()> {
    match v {
        JsonValue::Null => out.push_str("null"),
        JsonValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        JsonValue::Number(x) => double(*x, out),
        JsonValue::NumberText(digits) => number(digits, out)?,
        JsonValue::String(s) => string(s, out),
        JsonValue::Array(all) => {
            out.push('[');
            for (i, item) in all.iter().enumerate() {
                out.push_str(if i == 0 { "" } else { ", " });
                write(item, out)?;
            }
            out.push(']');
        }
        JsonValue::Object(members) => {
            let mut members: Vec<_> = members.iter().rev().collect();
            members.sort_by_key(|(key, _)| (key.len(), key.as_bytes()));
            members.dedup_by_key(|(key, _)| key);
            out.push('{');
            for (i, (key, item)) in members.into_iter().enumerate() {
                out.push_str(if i == 0 { "" } else { ", " });
                string(key, out);
                out.push_str(": ");
                write(item, out)?;
            }
            out.push('}');
        }
    }
    Some(())
}

fn number(digits: &str, out: &mut String) -> Option<()> {
    // an integer of 64 bits, signed or not, stays one
    let whole = digits.parse::<i64>().map(i128::from);
    match whole.or_else(|_| digits.parse::<u64>().map(i128::from)) {
        Ok(n) => out.push_str(&alloc::format!("{n}")),
        Err(_) => double(digits.parse().ok()?, out),
    }
    Some(())
}

/// The shortest digits that read back, with an exponent for a whole number
/// from 1e15 up and for one below 1e-15, and `.0` on any other whole one.
fn double(x: f64, out: &mut String) {
    let (plain, scientific) = (alloc::format!("{x}"), alloc::format!("{x:e}"));
    let whole = !plain.contains('.');
    let exponent = scientific.split_once('e').and_then(|(_, e)| e.parse().ok());
    let long = exponent.is_some_and(|e: i32| e < -15 || (whole && e > 14));
    out.push_str(if long { &scientific } else { &plain });
    out.push_str(if whole && !long { ".0" } else { "" });
}

fn string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => out.push_str(&alloc::format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
}
