//! A SQL function's arguments bound into its body keep the user types they
//! are declared as: an enum's, a domain's or a row type's value carries no
//! type of its own, so a bare literal of it read `text`, the base type or
//! `record` where PostgreSQL 18.6 reads the declared type
//! (`pg_typeof($1)` in a body taking `pt` is `pt`).

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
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
