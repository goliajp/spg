//! What `'…'::regtype` reads beyond a plain type name.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

use super::EvalError;

/// A quoted name, `"int4"` or `"char"[]`: a built-in type by its catalog
/// name exactly as written (`"char"` is the one-byte type, not
/// `character`); the keyword spellings exist only unquoted. `None` for a
/// name that is not quoted.
pub(crate) fn quoted(s: &str) -> Option<Result<Value<'static>, EvalError>> {
    let rest = s.strip_prefix('"')?;
    let close = rest.find('"')?;
    let (inner, dims) = (&rest[..close], &rest[close + 1..]);
    let oid = (inner == inner.to_ascii_lowercase())
        .then(|| crate::system_catalog::builtin_type_oid(&alloc::format!("{inner}{dims}")))
        .flatten();
    let named = oid.and_then(|o| crate::conversions::regtype_oid_to_name_owned(o).map(|n| (o, n)));
    Some(match named {
        Some((oid, name)) => Ok(Value::RegType(oid, name.into_boxed_str())),
        None => Err(EvalError::TypeMismatch {
            detail: alloc::format!("type \"{inner}\" does not exist"),
        }),
    })
}

/// `name` with each `(…)` modifier removed and its spaces collapsed:
/// `numeric(10,2)` is numeric.
pub(crate) fn without_typmods(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut rest = name;
    while let Some(open) = rest.find('(') {
        let Some(close) = rest[open..].find(')') else {
            break;
        };
        out.push_str(&rest[..open]);
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One of information_schema's domains, which only their schema reaches;
/// any other name is a type that does not exist.
pub(crate) fn information_schema_domain(s: &str) -> Result<Value<'static>, EvalError> {
    match (crate::system_catalog::INFORMATION_SCHEMA_DOMAINS.iter())
        .find(|(n, ..)| n.eq_ignore_ascii_case(s.trim()))
    {
        Some((n, _, oid)) => Ok(Value::RegType(*oid, (*n).into())),
        None => Err(EvalError::TypeMismatch {
            detail: alloc::format!("type \"{s}\" does not exist"),
        }),
    }
}

/// The name a `regtype` input looks a user type up by, as PostgreSQL 18.6
/// searches the path: a bare built-in name the session's path shadows names
/// the shadowing type, written with its schema; any other bare built-in
/// name, or one written with `pg_catalog`, names the built-in and no user
/// type.
pub(crate) fn user_lookup(written: &str, engine: Option<&crate::Engine>) -> Option<String> {
    let name = written.trim();
    if let Some((schema, _)) = name.rsplit_once('.') {
        return (!schema.trim_matches('"').eq_ignore_ascii_case("pg_catalog"))
            .then(|| String::from(name));
    }
    let bare = name.trim_matches('"');
    if crate::conversions::regtype_name_to_oid(bare).is_none() {
        return Some(String::from(name));
    }
    let schema = engine?.with_shadowed_types(|types| {
        let found = types.iter().find(|(b, _)| b == bare);
        found.map(|(_, schema)| schema.clone())
    })?;
    Some(alloc::format!("{schema}.{bare}"))
}
