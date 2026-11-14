//! An untyped string beside an operand of a known type. PostgreSQL 18.6
//! resolves the operator before any row is read: it refuses one that does
//! not exist or that it cannot choose (`date + 'x'` could take an integer,
//! an interval or a time), and reads the string as the operand type of the
//! one it reaches, so text that is not of that type fails as its input.

use spg_sql::ast::{BinOp, Expr, Literal};
use spg_storage::{Catalog, ColumnSchema};

use crate::default_text::{Arg, Unresolved, pick_operator, untyped_type};
use crate::{EngineError, eval::EvalError};

pub(super) fn check(
    lhs: &Expr,
    op: BinOp,
    rhs: &Expr,
    cols: &[ColumnSchema],
    cat: &Catalog,
) -> Result<(), EngineError> {
    let (text, other, left) = match (lhs, rhs) {
        (Expr::Literal(Literal::String(s)), o) => (s, o, true),
        (o, Expr::Literal(Literal::String(s))) => (s, o, false),
        _ => return Ok(()),
    };
    let Some(sym) = crate::user_operators::builtin_named::binary_symbol(op) else {
        return Ok(());
    };
    // a user or an extension operator of the name takes part in a resolution
    // this does not make
    let trgm = cat
        .extensions()
        .keys()
        .any(|k| k.eq_ignore_ascii_case("pg_trgm"));
    if !cat.operators_named(&sym).is_empty()
        || trgm
            && crate::system_catalog::TRGM_OPERATORS
                .iter()
                .any(|(n, _)| *n == sym)
    {
        return Ok(());
    }
    let Some(ty) = super::typed(other, cols) else {
        return Ok(());
    };
    let oid = crate::system_catalog::pg_type_oid(ty);
    if crate::system_catalog::builtin_types::category(oid).is_none() {
        return Ok(());
    }
    let (l, r) = if left {
        (Arg::Unknown, Arg::Known(oid))
    } else {
        (Arg::Known(oid), Arg::Unknown)
    };
    let refusal = match pick_operator(&sym, l, r) {
        Ok(params) => return untyped_type(params, oid, left).map_or(Ok(()), |p| read_as(text, p)),
        Err(Unresolved::Missing) => "does not exist",
        Err(Unresolved::Ambiguous) => "is not unique",
    };
    let named = (crate::eval::pg_typeof_name_for_datatype(ty))
        .or_else(|| crate::conversions::regtype_oid_to_name(oid))
        .unwrap_or("unknown");
    let (ln, rn) = if left {
        ("unknown", named)
    } else {
        (named, "unknown")
    };
    let hint = if refusal == "is not unique" {
        "Could not choose a best candidate operator."
    } else {
        "No operator matches the given name and argument types."
    };
    Err(EngineError::Eval(EvalError::TypeMismatch {
        detail: alloc::format!(
            "operator {refusal}: {ln} {sym} {rn}\nHINT:  {hint} You might need to add explicit \
             type casts."
        ),
    }))
}

/// The string read as the operand type `p` it reaches.
fn read_as(text: &str, p: i64) -> Result<(), EngineError> {
    // an array's oid is named by the built-in type table: `integer[]`
    let name = (crate::conversions::regtype_oid_to_name(p).map(alloc::string::String::from))
        .or_else(|| crate::system_catalog::builtin_types::name(p));
    let Some(ty) = name
        .as_deref()
        .and_then(crate::conversions::type_name_to_data_type)
    else {
        return Ok(());
    };
    // a relative word is read when the statement runs
    if crate::eval::relative_dates::relative_word_target(text, ty).is_some() {
        return Ok(());
    }
    match crate::conversions::coerce_value(spg_storage::Value::text(text), ty, "", 0) {
        Err(EngineError::Eval(ev)) => Err(EngineError::Eval(ev)),
        _ => Ok(()),
    }
}
