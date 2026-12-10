//! An untyped string compared with a value of an enum, of an array of it
//! or of a range over it is read as that type before any row, so a string
//! naming no label is refused as PostgreSQL 18.6 refuses it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal};
use spg_storage::{Catalog, ColumnSchema};

use crate::EngineError;
use crate::eval::EvalError;

/// An untyped string compared with an enum value is one of its labels,
/// whether the enum comes from a column, a cast, a call or a subquery;
/// beside an array of the enum it is an array literal of its labels.
pub(super) fn label(
    with: &Expr,
    e: &Expr,
    cols: &[ColumnSchema],
    cat: &Catalog,
) -> Result<(), EngineError> {
    let Expr::Literal(Literal::String(text)) = e else {
        return Ok(());
    };
    let Some(key) = enum_key(with, cols, cat) else {
        return Ok(());
    };
    // a domain over an array of an enum reads an array of its labels
    let key = if over_array(cat, &key) {
        cat.domain_enum_base(&key).map(String::from).unwrap_or(key)
    } else {
        key
    };
    let (key, items) = match range_bounds(with, &key, text, cat)? {
        Some((sub, bounds)) => (sub, Some(bounds)),
        None => (key, None),
    };
    let Some(t) = cat.enum_types().get(&key) else {
        return Ok(());
    };
    let items = match items {
        Some(bounds) => bounds,
        None if is_array(with, cols, cat) => {
            // text that is no array literal is refused when the statement runs
            let Ok(items) = crate::conversions::decode_text_array_literal(text) else {
                return Ok(());
            };
            items
        }
        None => alloc::vec![Some(text.clone())],
    };
    match (items.iter().flatten()).find(|i| !t.labels.contains(i)) {
        Some(bad) => Err(EngineError::Eval(EvalError::TypeMismatch {
            detail: alloc::format!(
                "invalid input value for enum {}: \"{bad}\"",
                crate::user_type_arrays::typeof_shown(cat, &key)
            ),
        })),
        None => Ok(()),
    }
}

/// The key of the enum, or of the range over one, `with` is of.
fn enum_key(with: &Expr, cols: &[ColumnSchema], cat: &Catalog) -> Option<String> {
    match with {
        Expr::Column(c) => {
            let k = crate::describe::columns::column(cols, c)?;
            match k.user_domain_type.as_deref() {
                Some(d) => Some(String::from(d)).filter(|d| over_array(cat, d)),
                None => cat.stored_type_key(k.user_enum_type.as_deref()?),
            }
        }
        Expr::ScalarSubquery(s) if s.from.is_some() => {
            let typing = crate::describe_sample::Typing::Static;
            match crate::describe::describe_select_columns(s, cat, typing, &[], 0).as_slice() {
                [k] => (k.user_enum_type.as_deref())
                    .or(k.user_range_type.as_deref())
                    .and_then(|t| cat.stored_type_key(t)),
                _ => None,
            }
        }
        _ => crate::eval::user_type_key_of(with, cols, cat),
    }
}

/// When `key` is a range over an enum, that enum's key and the finite
/// bounds `text` gives, read as a range literal; `max` and `min` take no
/// range, which their call says first.
fn range_bounds(
    with: &Expr,
    key: &str,
    text: &str,
    cat: &Catalog,
) -> Result<Option<(String, Vec<Option<String>>)>, EngineError> {
    let aggregate = matches!(with,
        Expr::FunctionCall { name, .. } | Expr::WindowFunction { name, .. }
        if name.eq_ignore_ascii_case("max") || name.eq_ignore_ascii_case("min"));
    let sub = (cat.range_type_of(key)).filter(|(_, multi)| !multi && !aggregate);
    let Some(sub) = sub.and_then(|(def, _)| def.subtype_type.clone()) else {
        return Ok(None);
    };
    let parts = crate::range_user::scan(text).map_err(|why| {
        EngineError::Eval(EvalError::TypeMismatch {
            detail: alloc::format!("malformed range literal: \"{text}\"\nDETAIL:  {why}"),
        })
    })?;
    let finite = parts.into_iter().flat_map(|((_, lo), (hi, _))| [lo, hi]);
    let bounds = (finite.filter(|b| !b.is_empty()))
        .map(|b| Some(crate::range_user::unquote(b)))
        .collect();
    Ok(Some((sub, bounds)))
}

fn is_array(with: &Expr, cols: &[ColumnSchema], cat: &Catalog) -> bool {
    crate::describe::describe_expr_in(with, cols, Some(cat))
        .is_some_and(|s| crate::describe::array_element_type(s.ty).is_some())
}

/// Whether `key` is a domain declared over an array.
pub(super) fn over_array(cat: &Catalog, key: &str) -> bool {
    (cat.domain_types().get(key))
        .is_some_and(|d| crate::describe::array_element_type(d.base_type).is_some())
}
