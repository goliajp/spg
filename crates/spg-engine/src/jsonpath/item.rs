//! The values a jsonpath evaluates over: jsonb items (shared, cheap to
//! clone) plus the datetime items the datetime methods produce.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::bignum::BigNumeric;

use crate::json::JsonValue;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DtKind {
    Date,
    Time,
    TimeTz,
    Timestamp,
    TimestampTz,
}

/// `v` is days (date), microseconds of day (time / timetz), wall
/// microseconds (timestamp) or UTC microseconds (timestamptz); `tz` is
/// the display offset in seconds east of UTC (timetz / timestamptz)
#[derive(Debug, Clone, Copy)]
pub(crate) struct Dt {
    pub kind: DtKind,
    pub v: i64,
    pub tz: i32,
}

#[derive(Debug, Clone)]
pub(crate) enum J {
    Null,
    Bool(bool),
    Num(Rc<BigNumeric>),
    Str(Rc<str>),
    Arr(Rc<Vec<J>>),
    Obj(Rc<Vec<(Rc<str>, J)>>),
    Dt(Dt),
}

impl J {
    pub(crate) fn num(v: BigNumeric) -> Self {
        Self::Num(Rc::new(v))
    }

    pub(crate) fn str(s: &str) -> Self {
        Self::Str(Rc::from(s))
    }

    pub(crate) fn as_num(&self) -> Option<&BigNumeric> {
        match self {
            Self::Num(n) => Some(n),
            _ => None,
        }
    }

    pub(crate) fn is_container(&self) -> bool {
        matches!(self, Self::Arr(_) | Self::Obj(_))
    }

    /// address identifying a container inside its document
    pub(crate) fn container_id(&self) -> Option<usize> {
        match self {
            Self::Arr(a) => Some(Rc::as_ptr(a).cast::<()>() as usize),
            Self::Obj(o) => Some(Rc::as_ptr(o).cast::<()>() as usize),
            _ => None,
        }
    }

    /// children in jsonb order (object values, array elements)
    pub(crate) fn children(&self) -> Vec<J> {
        match self {
            Self::Arr(a) => a.iter().cloned().collect(),
            Self::Obj(o) => o.iter().map(|(_, v)| v.clone()).collect(),
            _ => Vec::new(),
        }
    }

    pub(crate) fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Bool(_) => "boolean",
            Self::Num(_) => "number",
            Self::Str(_) => "string",
            Self::Arr(_) => "array",
            Self::Obj(_) => "object",
            Self::Dt(d) => match d.kind {
                DtKind::Date => "date",
                DtKind::Time => "time without time zone",
                DtKind::TimeTz => "time with time zone",
                DtKind::Timestamp => "timestamp without time zone",
                DtKind::TimestampTz => "timestamp with time zone",
            },
        }
    }

    /// a document tree in jsonb shape: keys sorted, duplicates last-wins
    pub(crate) fn from_json(v: &JsonValue) -> Self {
        match v {
            JsonValue::Null => Self::Null,
            JsonValue::Bool(b) => Self::Bool(*b),
            JsonValue::Number(x) => Self::num(super::num::float8_numeric(*x)),
            JsonValue::NumberText(t) => Self::num(
                super::num::parse_decimal(t).unwrap_or_else(|| BigNumeric::from_i128(0, 0)),
            ),
            JsonValue::String(s) => Self::str(s),
            JsonValue::Array(items) => {
                Self::Arr(Rc::new(items.iter().map(Self::from_json).collect()))
            }
            JsonValue::Object(entries) => {
                let mut out: Vec<(Rc<str>, J)> = Vec::with_capacity(entries.len());
                for (k, v) in entries {
                    let v = Self::from_json(v);
                    match out.iter_mut().find(|(ek, _)| &**ek == k.as_str()) {
                        Some(slot) => slot.1 = v,
                        None => out.push((Rc::from(k.as_str()), v)),
                    }
                }
                out.sort_by(|a, b| key_order(&a.0, &b.0));
                Self::Obj(Rc::new(out))
            }
        }
    }

    pub(crate) fn to_json(&self) -> JsonValue {
        match self {
            Self::Null => JsonValue::Null,
            Self::Bool(b) => JsonValue::Bool(*b),
            Self::Num(n) => JsonValue::NumberText(n.to_decimal_str()),
            Self::Str(s) => JsonValue::String(String::from(&**s)),
            Self::Arr(a) => JsonValue::Array(a.iter().map(Self::to_json).collect()),
            Self::Obj(o) => JsonValue::Object(
                o.iter()
                    .map(|(k, v)| (String::from(&**k), v.to_json()))
                    .collect(),
            ),
            Self::Dt(d) => JsonValue::String(super::dt::encode(d)),
        }
    }

    /// jsonb output text (`{"a": 1, "b": [1, 2]}`)
    pub(crate) fn write(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Self::Num(n) => out.push_str(&n.to_decimal_str()),
            Self::Str(s) => super::ast::escape_json(s, out),
            Self::Dt(d) => super::ast::escape_json(&super::dt::encode(d), out),
            Self::Arr(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    v.write(out);
                }
                out.push(']');
            }
            Self::Obj(o) => {
                out.push('{');
                for (i, (k, v)) in o.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    super::ast::escape_json(k, out);
                    out.push_str(": ");
                    v.write(out);
                }
                out.push('}');
            }
        }
    }

    pub(crate) fn text(&self) -> String {
        let mut s = String::new();
        self.write(&mut s);
        s
    }
}

/// jsonb object key order: shorter keys first, then bytewise
pub(crate) fn key_order(a: &str, b: &str) -> core::cmp::Ordering {
    a.len()
        .cmp(&b.len())
        .then_with(|| a.as_bytes().cmp(b.as_bytes()))
}

/// Byte offset of every container inside a jsonb document's binary
/// image, relative to the document's top container. PG derives the
/// `id` that `.keyvalue()` reports from these offsets.
pub(crate) fn container_offsets(doc: &J) -> hashbrown::HashMap<usize, u64> {
    let mut map = hashbrown::HashMap::new();
    let mut off = 0u64;
    lay(doc, &mut off, &mut map);
    map
}

fn pad4(off: &mut u64) {
    *off = (*off + 3) & !3;
}

fn lay(j: &J, off: &mut u64, map: &mut hashbrown::HashMap<usize, u64>) {
    match j {
        J::Arr(a) => {
            pad4(off);
            if let Some(id) = j.container_id() {
                map.insert(id, *off);
            }
            *off += 4 + 4 * a.len() as u64;
            for v in a.iter() {
                lay(v, off, map);
            }
        }
        J::Obj(o) => {
            pad4(off);
            if let Some(id) = j.container_id() {
                map.insert(id, *off);
            }
            *off += 4 + 8 * o.len() as u64;
            for (k, _) in o.iter() {
                *off += k.len() as u64;
            }
            for (_, v) in o.iter() {
                lay(v, off, map);
            }
        }
        J::Str(s) => *off += s.len() as u64,
        J::Num(n) => {
            pad4(off);
            *off += numeric_image_size(n);
        }
        J::Null | J::Bool(_) | J::Dt(_) => {}
    }
}

/// size of a numeric datum as jsonb stores it: varlena header, the short
/// or long numeric header, then two bytes per base-10000 digit
fn numeric_image_size(n: &BigNumeric) -> u64 {
    let text = n.to_decimal_str();
    let text = text.trim_start_matches('-');
    let (int_part, frac) = text.split_once('.').unwrap_or((text, ""));
    let int_part = int_part.trim_start_matches('0');
    let int_groups = int_part.len().div_ceil(4);
    let mut padded = "0".repeat(int_groups * 4 - int_part.len());
    padded.push_str(int_part);
    padded.push_str(frac);
    padded.push_str(&"0".repeat((4 - frac.len() % 4) % 4));
    let groups: Vec<&str> = (0..padded.len() / 4)
        .map(|i| &padded[i * 4..i * 4 + 4])
        .collect();
    let lead = groups.iter().take_while(|g| **g == "0000").count();
    let trail = groups.iter().rev().take_while(|g| **g == "0000").count();
    let ndigits = groups.len().saturating_sub(lead + trail);
    let weight = if ndigits == 0 {
        0
    } else {
        int_groups as i64 - 1 - lead as i64
    };
    let short = n.scale() <= 63 && (-64..=63).contains(&weight);
    4 + if short { 2 } else { 4 } + 2 * ndigits as u64
}
