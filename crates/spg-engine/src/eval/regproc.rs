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
    // information_schema's helpers are reached only through their schema
    let (bare, helpers) = match t.strip_prefix("information_schema.") {
        Some(rest) => (rest, true),
        None => (t.strip_prefix("pg_catalog.").unwrap_or(t), false),
    };
    // a quoted name is taken as written, an unquoted one folds to lower case
    let bare = match bare.strip_prefix('"').and_then(|b| b.strip_suffix('"')) {
        Some(quoted) => String::from(quoted),
        None => bare.to_ascii_lowercase(),
    };
    let bare = bare.as_str();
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
        [] => Err(EvalError::TypeMismatch {
            detail: alloc::format!("function \"{t}\" does not exist"),
        }),
        _ => Err(EvalError::TypeMismatch {
            detail: alloc::format!(
                "more than one function named \"{}\"",
                t.strip_prefix("pg_catalog.").unwrap_or(t)
            ),
        }),
    }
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
