//! `regproc` read from and written as text without a catalog: the
//! built-ins by name, information_schema's helpers through their schema.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_storage::Value;

use super::EvalError;

/// `'…'::regproc` without a catalog: a built-in function by name, or an
/// oid written as digits; `-` is oid 0.
pub(crate) fn cast_regproc(s: &str) -> Result<Value<'static>, EvalError> {
    let t = s.trim();
    if t == "-" {
        return Ok(Value::RegProc(0, "-".into()));
    }
    if let Ok(oid) = t.parse::<i64>() {
        return Ok(regproc_of_oid(oid));
    }
    let missing = || EvalError::TypeMismatch {
        detail: alloc::format!("function \"{t}\" does not exist"),
    };
    let parts = dotted_parts(t);
    let (schema, bare) = match parts.as_slice() {
        [name] => (None, name.as_str()),
        [schema, name] => (Some(schema.as_str()), name.as_str()),
        _ => {
            return Err(EvalError::TypeMismatch {
                detail: alloc::format!("cross-database references are not implemented: {t}"),
            });
        }
    };
    // information_schema's helpers are reached only through their schema
    let helpers = match schema {
        None | Some("pg_catalog") => false,
        Some("information_schema") => true,
        Some(_) => return Err(missing()),
    };
    let in_schema = crate::system_catalog::builtin_proc::in_information_schema;
    let mut hits: Vec<i64> = crate::system_catalog::builtin_procs()
        .filter(|(oid, n)| *n == bare && in_schema(*oid) == helpers)
        .map(|(oid, _)| oid)
        .collect();
    hits.sort_unstable();
    hits.dedup();
    match hits.as_slice() {
        [oid] => Ok(Value::RegProc(
            *oid,
            crate::system_catalog::builtin_proc::shown(*oid, bare).into(),
        )),
        [] => Err(missing()),
        _ => Err(EvalError::TypeMismatch {
            detail: alloc::format!("more than one function named \"{t}\""),
        }),
    }
}

/// The parts of a dotted name: split at each dot outside double quotes, a
/// quoted part taken as written (`""` a quote), an unquoted one folded to
/// lower case, the spaces around each dropped.
fn dotted_parts(t: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let (mut part, mut quoted, mut chars) = (String::new(), false, t.chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                part.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            '.' if !quoted => parts.push(core::mem::take(&mut part)),
            c if quoted => part.push(c),
            c if c.is_whitespace() => {}
            c => part.push(c.to_ascii_lowercase()),
        }
    }
    parts.push(part);
    parts
}

/// A regproc for an oid: the built-in's name, qualified when overloaded so it
/// would not come back to another, `-` for 0, else the number.
pub(crate) fn regproc_of_oid(oid: i64) -> Value<'static> {
    let funcs = crate::system_catalog::builtin_procs;
    let name = match funcs().find(|(o, _)| *o == oid) {
        _ if oid == 0 => String::from("-"),
        None => oid.to_string(),
        Some((_, n)) if funcs().filter(|f| f.1 == n).count() > 1 => {
            alloc::format!("pg_catalog.{}", super::strings::pg_quote_ident(n))
        }
        Some((_, n)) => {
            crate::system_catalog::builtin_proc::shown(oid, &super::strings::pg_quote_ident(n))
        }
    };
    Value::RegProc(oid, name.into())
}
