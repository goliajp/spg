//! ENUM and SET columns: a member by its name, or by its place.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, MysqlMembers, Value};

use super::Write;
use crate::EngineError;

fn same(a: &str, b: &str) -> bool {
    let fold = |s: &str| spg_storage::mysql_ci_fold(s.trim_end_matches(' '));
    fold(a) == fold(b)
}

/// A number's whole part, or a string of digits.
fn digits(v: &Value<'_>) -> Option<i128> {
    match v {
        Value::Text(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => s.parse().ok(),
        Value::Text(_) => None,
        _ => super::temporal::whole_part(v),
    }
}

pub(super) fn one(
    v: Value<'static>,
    all: &[String],
    col: &ColumnSchema,
    w: &mut Write<'_>,
) -> Result<Value<'static>, EngineError> {
    if let Value::Text(s) = &v
        && let Some(m) = all.iter().find(|m| same(m, s))
    {
        return Ok(Value::text(m.clone()));
    }
    let place = digits(&v).and_then(|n| usize::try_from(n).ok());
    match place.and_then(|n| all.get(n.checked_sub(1)?)) {
        Some(m) => Ok(Value::text(m.clone())),
        None => w.truncated(col, Value::text("")),
    }
}

pub(super) fn set(
    v: Value<'static>,
    all: &[String],
    col: &ColumnSchema,
    w: &mut Write<'_>,
) -> Result<Value<'static>, EngineError> {
    let mut bits = 0u64;
    let mut whole = true;
    match &v {
        Value::Text(s) => {
            for part in s.split(',').filter(|_| !s.is_empty()) {
                match all.iter().position(|m| same(m, part)) {
                    Some(i) => bits |= 1 << i,
                    None => whole = false,
                }
            }
        }
        _ => whole = false,
    }
    if !whole && let Some(n) = digits(&v) {
        let mask = u64::MAX >> (64 - all.len().clamp(1, 64));
        bits = u64::try_from(n).unwrap_or(0) & mask;
        whole = i128::from(bits) == n;
    }
    let chosen = all.iter().enumerate().filter(|(i, _)| bits >> i & 1 == 1);
    let names: Vec<&str> = chosen.map(|(_, m)| m.as_str()).collect();
    let stored = Value::text(names.join(","));
    if whole {
        Ok(stored)
    } else {
        w.truncated(col, stored)
    }
}

/// The number an ENUM or SET column's value is.
pub(super) fn place(v: &Value<'_>, from: &MysqlMembers) -> Option<Value<'static>> {
    let Value::Text(s) = v else {
        return None;
    };
    let at = |all: &[String], name: &str| all.iter().position(|m| m == name);
    let n = match from {
        MysqlMembers::Enum(all) => at(all, s).map_or(0, |i| i as u64 + 1),
        MysqlMembers::Set(all) => s
            .split(',')
            .filter_map(|m| at(all, m))
            .fold(0, |bits, i| bits | 1 << i),
    };
    Some(Value::numeric(i128::from(n), 0))
}
