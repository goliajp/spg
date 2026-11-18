//! An expression as the catalog keeps it for a policy or a column default:
//! its functions and types named as written (`s.pos`), never by the catalog
//! key a statement binds them to, which no parser reads back.

use alloc::string::String;

use spg_sql::ast::{CastTarget, Expr};
use spg_sql::namespace::{PUBLIC, SEP, split_key};

/// A key as PostgreSQL shows it with `public` on the path: `s.f`, or `f`.
fn written(name: &mut String) {
    if name.contains(SEP) {
        let (schema, bare) = split_key(name);
        *name = if schema.is_empty() || schema == PUBLIC {
            bare.into()
        } else {
            alloc::format!("{schema}.{bare}")
        };
    }
}

/// `e` with each function and type it names named as written.
pub(crate) fn written_names(e: &Expr) -> Expr {
    let mut e = e.clone();
    let _ = e.for_each_node_mut::<()>(
        &mut |n| {
            match n {
                // a bare name a built-in also has reaches the built-in first
                Expr::FunctionCall { name, .. }
                    if name.contains(SEP)
                        && split_key(name).0 == PUBLIC
                        && crate::system_catalog::has_builtin_named(split_key(name).1) =>
                {
                    *name = alloc::format!("{PUBLIC}.{}", split_key(name).1);
                }
                Expr::FunctionCall { name, .. } => written(name),
                Expr::Cast {
                    target: CastTarget::Named(t),
                    ..
                } => written(t),
                _ => {}
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    e
}
