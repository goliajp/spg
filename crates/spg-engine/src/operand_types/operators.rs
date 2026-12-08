//! A binary operator over operands of known types, or one of known type
//! and an untyped string. PostgreSQL 18.6 resolves the operator before any
//! row is read: it refuses one that does not exist (`date + bigint`) or
//! that it cannot choose (`date + 'x'` could take an integer, an interval
//! or a time), and reads an untyped string as the operand type of the one
//! it reaches, so text that is not of that type fails as its input.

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
    let Some(sym) = crate::user_operators::builtin_named::binary_symbol(op) else {
        return Ok(());
    };
    // a user or an extension operator of the name takes part in a resolution
    // this does not make, and answers a type this does not know
    let foreign = |op: BinOp| {
        let Some(sym) = crate::user_operators::builtin_named::binary_symbol(op) else {
            return false;
        };
        let trgm = (cat.extensions().keys()).any(|k| k.eq_ignore_ascii_case("pg_trgm"));
        !cat.operators_named(&sym).is_empty()
            || trgm && (crate::system_catalog::TRGM_OPERATORS.iter()).any(|(n, _)| *n == sym)
    };
    if foreign(op) {
        return Ok(());
    }
    // each side's type and its name, an untyped string's unknown; a type
    // that is not a built-in one is left to the evaluation
    let side = |e: &Expr| -> Option<(Arg, &'static str)> {
        if matches!(e, Expr::Literal(Literal::String(_))) {
            return Some((Arg::Unknown, "unknown"));
        }
        if let Expr::Binary { op, .. } = e
            && foreign(*op)
        {
            return None;
        }
        // a parameter's type, or a bare NULL's (an outer row's key substituted
        // in), is not known here
        let mut open = bare_null(e);
        crate::describe::walk_expr(e, &mut |n| open |= matches!(n, Expr::Placeholder(_)));
        if open {
            return None;
        }
        let user = crate::range_user::projected(e, cols, cat).map(|(_, ty)| ty);
        let ty = user.or_else(|| super::typed(e, cols))?;
        if let Some(oid) = crate::stmt_ranges::type_oid(ty) {
            return Some((Arg::Known(oid), crate::stmt_ranges::type_name(ty)?));
        }
        let oid = crate::system_catalog::pg_type_oid(ty);
        crate::system_catalog::builtin_types::category(oid)?;
        let named = (crate::eval::pg_typeof_name_for_datatype(ty))
            .or_else(|| crate::conversions::regtype_oid_to_name(oid))
            .unwrap_or("unknown");
        Some((Arg::Known(oid), named))
    };
    let (Some((l, ln)), Some((r, rn))) = (side(lhs), side(rhs)) else {
        return Ok(());
    };
    let refusal = match (pick_operator(&sym, l, r), l, r, lhs, rhs) {
        (Ok(params), Arg::Unknown, Arg::Known(t), Expr::Literal(Literal::String(text)), _) => {
            return untyped_type(params, t, true).map_or(Ok(()), |p| read_as(text, p));
        }
        (Ok(params), Arg::Known(t), Arg::Unknown, _, Expr::Literal(Literal::String(text))) => {
            let read = untyped_type(params, t, false).map_or(Ok(()), |p| read_as(text, p));
            return after_column(read, lhs, text);
        }
        (Ok(_), ..) => return Ok(()),
        // two untyped strings are resolved by rules of their own
        (Err(_), Arg::Unknown, Arg::Unknown, ..) => return Ok(()),
        (Err(Unresolved::Missing), ..) => "does not exist",
        (Err(Unresolved::Ambiguous), ..) => "is not unique",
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

/// A string refused right after the column it is compared with is the
/// first literal spelt so from that column on, not the first in the text.
fn after_column(read: Result<(), EngineError>, with: &Expr, text: &str) -> Result<(), EngineError> {
    let Expr::Column(c) = with else {
        return read;
    };
    match c.token.index() {
        Some(from) => read.map_err(|inner| literal_after(from, text, inner)),
        None => read,
    }
}

/// `inner`, about the string `text` written after token `from`, at the
/// first literal spelt `'text'` from there on.
pub(crate) fn literal_after(from: usize, text: &str, inner: EngineError) -> EngineError {
    // a literal written with escapes or dollar quotes is not spelt `'text'`
    if text.contains(['\'', '\\']) {
        return inner;
    }
    EngineError::Located {
        at: spg_sql::element_position::Element::Word {
            from,
            word: alloc::format!("'{text}'"),
            nth: 0,
        },
        inner: alloc::boxed::Box::new(inner),
    }
}

/// Whether `e` computes over a NULL no cast types.
fn bare_null(e: &Expr) -> bool {
    match e {
        Expr::Literal(Literal::Null) => true,
        Expr::Binary { lhs, rhs, .. } => bare_null(lhs) || bare_null(rhs),
        Expr::Unary { expr, .. } => bare_null(expr),
        _ => false,
    }
}

/// The string read as the operand type `p` it reaches.
pub(crate) fn read_as(text: &str, p: i64) -> Result<(), EngineError> {
    // jsonpath travels as text, so its input function is called directly
    if p == 4072 {
        return (crate::json::jsonpath::canonical(text).map(|_| ())).map_err(EngineError::Eval);
    }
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
