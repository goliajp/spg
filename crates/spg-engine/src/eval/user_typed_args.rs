//! A SQL function's arguments bound into its body keep the user types they
//! are declared as: an enum's, a domain's or a row type's value carries no
//! type of its own, so a bare literal of it read `text`, the base type or
//! `record` where PostgreSQL 18.6 reads the declared type
//! (`pg_typeof($1)` in a body taking `pt` is `pt`).

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal};
use spg_storage::{Catalog, FunctionDef};

/// Each parameter's declared type where it is a user type, else empty.
pub(crate) fn declared(cat: &Catalog, def: &FunctionDef) -> Vec<String> {
    let types =
        spg_storage::function_arg_types(&spg_storage::signature::input_args(&def.args_repr));
    types
        .into_iter()
        .map(|t| {
            let stored = crate::user_type_arrays::resolve_stored_type(cat, &t).or_else(|| {
                // a table's row type, the relation's key
                let rel = crate::system_catalog::proc_args::stored_relation(cat, &t)?;
                Some((rel, false))
            });
            match stored {
                // by its key, a public one written with its schema, so the search path does not
                // decide which type it is
                Some((key, array)) => {
                    let sep = spg_sql::namespace::SEP;
                    let qualified = if key.contains(sep) {
                        key
                    } else {
                        alloc::format!("public{sep}{key}")
                    };
                    alloc::format!("{qualified}{}", if array { "_array" } else { "" })
                }
                None => String::new(),
            }
        })
        .collect()
}

/// `lit`, the value of a parameter declared `ty`, cast to it when it is a
/// user type.
pub(crate) fn typed(lit: Expr, ty: Option<&String>) -> Expr {
    let Some(t) = ty.filter(|t| !t.is_empty()) else {
        return lit;
    };
    Expr::Cast {
        expr: alloc::boxed::Box::new(lit),
        target: spg_sql::ast::CastTarget::Named(t.clone()),
    }
}

/// The type a parameter's value is bound into a body as.
pub(crate) enum Bound {
    /// a user type's key, see [`declared`]: a value of it carries no type
    User(String),
    /// a built-in type, which a string or a NULL would not say it is
    BuiltIn(String),
}

/// Each parameter's [`Bound`] type, `None` for a polymorphic one.
pub(crate) fn binding(cat: &Catalog, def: &FunctionDef) -> Vec<Option<Bound>> {
    let written =
        spg_storage::function_arg_types(&spg_storage::signature::input_args(&def.args_repr));
    let built_in = |t: &String| {
        let lower = t.trim().to_ascii_lowercase();
        let polymorphic = lower.starts_with("any") || lower == "record";
        (!polymorphic && crate::conversions::type_name_to_data_type(&lower).is_some())
            .then(|| Bound::BuiltIn(t.clone()))
    };
    let user = declared(cat, def)
        .into_iter()
        .map(|t| (!t.is_empty()).then_some(Bound::User(t)));
    user.zip(&written)
        .map(|(u, t)| u.or_else(|| built_in(t)))
        .collect()
}

/// `lit`, an argument's value, cast to the type it is declared as where the
/// constant alone would not say it: a user type's always, a built-in one's
/// for an untyped string or NULL (`tags || x`, x text, is no array literal).
pub(crate) fn bound(lit: Expr, ty: Option<&Option<Bound>>) -> Expr {
    let untyped = matches!(lit, Expr::Literal(Literal::String(_) | Literal::Null));
    match ty {
        Some(Some(Bound::User(t))) => typed(lit, Some(t)),
        Some(Some(Bound::BuiltIn(t))) if untyped => typed(lit, Some(t)),
        _ => lit,
    }
}

/// `body` with each user-typed parameter it reads, by position or by name,
/// cast to its declared type.
pub(crate) fn cast_in(body: &mut Expr, names: &[String], declared: &[String]) {
    if declared.iter().all(String::is_empty) {
        return;
    }
    crate::expr_analysis::rewrite_nodes_mut(body, &mut |e| {
        let at = match e {
            Expr::Placeholder(n) => usize::from(*n).checked_sub(1),
            Expr::Column(c) if c.qualifier.is_none() => {
                names.iter().position(|n| n.eq_ignore_ascii_case(&c.name))
            }
            _ => return false,
        };
        let Some(ty) = at.and_then(|i| declared.get(i)).filter(|t| !t.is_empty()) else {
            return false;
        };
        let read = core::mem::replace(e, Expr::Placeholder(0));
        *e = typed(read, Some(ty));
        true
    });
}
