//! A column of a catalog type (`tid`, `cid`, `oidvector`, `int2vector`,
//! and the text-typed kinds) takes a string the way the type's input
//! function does.

use spg_storage::{DataType, Value};

use crate::eval::EvalError;

/// `text` as a value of `ty`, one of the types above.
pub(crate) fn from_text(text: &str, ty: DataType) -> Result<Value<'static>, EvalError> {
    let name = match ty {
        DataType::Tid => {
            return super::parse_tid_text(text).ok_or_else(|| EvalError::TypeMismatch {
                detail: alloc::format!("invalid input syntax for type tid: \"{text}\""),
            });
        }
        DataType::Cid => "cid",
        DataType::OidVector => "oidvector",
        // through the cast, which refuses any value of an internal type
        DataType::TextTyped(kind) => {
            let target = spg_sql::ast::CastTarget::Named(kind.type_name().into());
            return super::cast_value(Value::text(alloc::string::String::from(text)), target);
        }
        _ => "int2vector",
    };
    let v = super::cast_catalog_scalar(name, &Value::text(alloc::string::String::from(text)));
    v.map(|v| v.unwrap_or(Value::Null))
}

/// A snapshot's `xmin:xmax:xip,...` in the form PostgreSQL prints it, or
/// `None` where its input function refuses the text. Each number may carry
/// leading blanks and a `+`; xmin is at least 1 and at most xmax, and the
/// in-progress ids lie in `[xmin, xmax)` in ascending order, duplicates
/// dropped. A trailing comma is accepted.
pub(crate) fn snapshot_canonical(text: &str) -> Option<alloc::string::String> {
    fn number(rest: &mut &str) -> Option<u64> {
        let s = rest.trim_start();
        let s = s.strip_prefix('+').unwrap_or(s);
        let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
        let n = s.get(..end).filter(|d| !d.is_empty())?.parse().ok()?;
        *rest = &s[end..];
        Some(n)
    }
    let mut rest = text;
    let xmin = number(&mut rest)?;
    rest = rest.strip_prefix(':')?;
    let xmax = number(&mut rest)?;
    rest = rest.strip_prefix(':')?;
    if xmin == 0 || xmin > xmax {
        return None;
    }
    let mut xip: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
    while !rest.is_empty() {
        let x = number(&mut rest)?;
        if x < xmin || x >= xmax || xip.last().is_some_and(|&last| x < last) {
            return None;
        }
        if xip.last() != Some(&x) {
            xip.push(x);
        }
        if !rest.is_empty() {
            rest = rest.strip_prefix(',')?;
        }
    }
    let list: alloc::vec::Vec<alloc::string::String> =
        xip.iter().map(alloc::string::ToString::to_string).collect();
    Some(alloc::format!("{xmin}:{xmax}:{}", list.join(",")))
}
