//! A domain-typed column handed to an operator or a function is coerced to
//! its base type first, and PostgreSQL 18.6's deparse shows that coercion:
//! `dbl((a)::integer)`, `((a)::integer + 1)`, `upper((s)::text)`. The
//! column standing alone, or under a cast of its own, stays bare.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::Expr;

use super::Ctx;

/// The base type a domain column `e` is coerced to, by its deparse name.
fn base_of(e: &Expr, cx: &Ctx<'_>) -> Option<String> {
    let Expr::Column(c) = e else { return None };
    let col = cx.cols.iter().find(|k| k.name == c.name)?;
    col.user_domain_type.as_ref()?;
    Some(match &col.user_enum_type {
        Some(name) => crate::qualify::user_object_name(name, cx.cat.is_some()),
        None => crate::system_catalog::pg_data_type_text(col.ty),
    })
}

/// `e` in a domain's CHECK where `VALUE` is the keyword, not a column to
/// quote: alone, or under COLLATE as the tree's `(operand COLLATE name)`.
pub(super) fn value_keyword(e: &Expr, cx: &Ctx<'_>) -> Option<String> {
    match e {
        _ if !cx.domain => None,
        Expr::Column(c) if c.qualifier.is_none() && c.name == super::VALUE => {
            Some(String::from(super::VALUE))
        }
        Expr::Collate { expr, .. } => {
            let (whole, operand) = (format!("{e}"), format!("{expr}"));
            Some(format!(
                "({}{}",
                super::render(expr, cx),
                &whole[1 + operand.len()..]
            ))
        }
        _ => None,
    }
}

/// `e` as an operand, when it is a domain column.
pub(super) fn coerced(e: &Expr, cx: &Ctx<'_>) -> Option<String> {
    let base = base_of(e, cx)?;
    Some(if cx.pretty {
        format!("{e}::{base}")
    } else {
        format!("({e})::{base}")
    })
}

/// Whether a domain column sits anywhere in `e`, so that its operators are
/// laid out one by one rather than printed whole.
pub(super) fn reaches_one(e: &Expr, cx: &Ctx<'_>) -> bool {
    let mut found = false;
    let _ = e.clone().for_each_node_mut::<()>(
        &mut |node| {
            found |= base_of(node, cx).is_some();
            Ok(())
        },
        &mut |_| Ok(()),
    );
    found
}

/// Whether `inner` is a column of the domain `ty` names, whose cast to it
/// changes nothing.
pub(super) fn is_own_domain(inner: &Expr, ty: &str, cx: &Ctx<'_>) -> bool {
    let Expr::Column(c) = inner else { return false };
    cx.cols.iter().any(|k| {
        k.name == c.name
            && k.user_domain_type.as_deref().is_some_and(|d| {
                spg_sql::namespace::bare_of(d).eq_ignore_ascii_case(spg_sql::namespace::bare_of(ty))
            })
    })
}
