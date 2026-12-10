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

/// [`super::eval_cast_arm`], a built-in `regtype` it gives named as the
/// search path shows it.
#[inline(never)]
pub(super) fn cast(
    expr: &spg_sql::ast::Expr,
    target: &spg_sql::ast::CastTarget,
    row: &spg_storage::Row<'static>,
    ctx: &super::EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let v = super::eval_cast_arm(expr, target, row, ctx)?;
    Ok(crate::reg_names::built_in_regtype(v, ctx.catalog))
}

/// The name a `regtype` input looks a user type up by, as PostgreSQL 18.6
/// searches the path: a bare built-in name the session's path shadows names
/// the shadowing type, written with its schema; any other bare built-in
/// name, a keyword type name written without quotes (`numeric`), or one
/// written with `pg_catalog`, names the built-in and no user
/// type.
pub(crate) fn user_lookup(written: &str, engine: Option<&crate::Engine>) -> Option<String> {
    let name = written.trim();
    if let Some((schema, _)) = name.rsplit_once('.') {
        return (!schema.trim_matches('"').eq_ignore_ascii_case("pg_catalog"))
            .then(|| String::from(name));
    }
    // `numeric` unquoted is the built-in whatever the path holds; quoted it
    // is the type the path shadows the built-in with, if any
    let (head, brackets) = (name.strip_suffix("[]")).map_or((name, ""), |h| (h.trim_end(), "[]"));
    let quoted = head.starts_with('"');
    let stem = head.trim_matches('"');
    let folded = if quoted {
        String::from(stem)
    } else {
        stem.to_ascii_lowercase()
    };
    if engine.is_some_and(|e| e.active_catalog().keyword_type_is_built_in(&folded)) {
        if !quoted {
            return None;
        }
        let schema = shadowing_schema(engine?, stem)?;
        return Some(alloc::format!("{schema}.{stem}{brackets}"));
    }
    let bare = name.trim_matches('"');
    // `_text` is the built-in array by its own name
    let built_in = crate::conversions::regtype_name_to_oid(bare)
        .or_else(|| crate::system_catalog::builtin_type_oid(bare));
    if built_in.is_none() {
        return Some(String::from(name));
    }
    // an array, `x[]` or `_x`, is looked up by its element
    let (elem, array) = match bare.strip_suffix("[]") {
        Some(elem) => (elem.trim_end(), "[]"),
        None => match bare.strip_prefix('_') {
            Some(elem) if crate::conversions::regtype_name_to_oid(elem).is_some() => (elem, "[]"),
            _ => (bare, ""),
        },
    };
    let schema = shadowing_schema(engine?, elem)?;
    Some(alloc::format!("{schema}.{elem}{array}"))
}

/// The schema of the user type that the session's path reaches for the bare
/// built-in type name `bare` ahead of the built-in.
fn shadowing_schema(engine: &crate::Engine, bare: &str) -> Option<String> {
    engine.with_shadowed_types(|types| {
        let found = types.iter().find(|(b, _)| b == bare);
        found.map(|(_, schema)| schema.clone())
    })
}
