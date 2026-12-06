//! What an installed extension brings, named in a definition the way
//! PostgreSQL 18.6 writes it: with the extension's schema where the search
//! path does not reach it (pg_dump's empty path), as `public.l2_normalize`,
//! `'[1]'::public.vector` and `e OPERATOR(public.<->) q`, so the definition
//! restores; bare where it does. SPG keeps these bare, its extension
//! objects being built in, and writes them so only when it shows them.

use alloc::string::String;

use spg_sql::ast::{CastTarget, Expr};
use spg_sql::namespace::{is_qualified, qualified_key, written_key};
use spg_storage::{Catalog, ColumnSchema};

use crate::system_catalog::extension_types::{extension_of, type_of};

/// The schema extension `ext` is installed in, when the path leaves it out.
fn hidden_schema<'c>(cat: &'c Catalog, ext: &str) -> Option<&'c String> {
    cat.extensions().get(ext).filter(|s| !cat.schema_on_path(s))
}

/// `base` (`vector`, `halfvec(3)`, `hstore_array`) when it names an
/// extension's type: the type and what follows its name.
fn extension_type(base: &str) -> Option<(&'static str, &str)> {
    let lower = base.to_ascii_lowercase();
    let end = lower.find(['(', '[', '_']).unwrap_or(lower.len());
    let ty = ["vector", "halfvec", "hstore"]
        .into_iter()
        .find(|t| lower[..end] == **t)?;
    Some((ty, &base[end..]))
}

/// Write `n` for `cat`'s path when it calls, casts to or applies something
/// an extension brings; `cols` types the columns an operand reads.
pub(crate) fn write_node(n: &mut Expr, cat: &Catalog, cols: &[ColumnSchema]) {
    match n {
        Expr::FunctionCall { name, .. } if !is_qualified(name) => {
            let bare = name.to_ascii_lowercase();
            if let Some(schema) =
                crate::extension::supplying_extension(&bare).and_then(|x| hidden_schema(cat, x))
            {
                *name = written_key(&qualified_key(schema, name));
            }
        }
        Expr::Cast { target, .. } => {
            let written = match target {
                CastTarget::Vector => String::from("vector"),
                CastTarget::Named(t) if !is_qualified(t) => t.clone(),
                _ => return,
            };
            if let Some((ty, rest)) = extension_type(&written)
                && let Some(schema) = extension_of(ty).and_then(|x| hidden_schema(cat, x))
            {
                let key = written_key(&qualified_key(schema, ty));
                // the parser's `_array`, which no qualified name reads back as
                let rest = rest
                    .strip_prefix("_array")
                    .map_or(String::from(rest), |r| alloc::format!("[]{r}"));
                *target = CastTarget::Named(alloc::format!("{key}{rest}"));
            }
        }
        Expr::Binary { lhs, op, rhs } => {
            let of = |e: &Expr| {
                let ext = extension_of(type_of(crate::describe::describe_expr_type(e, cols)?)?)?;
                hidden_schema(cat, ext)
            };
            if let Some(schema) = of(lhs).or_else(|| of(rhs)).cloned() {
                let name = written_key(&qualified_key(&schema, &alloc::format!("{op}")));
                let (lhs, rhs) = (lhs.clone(), rhs.clone());
                *n = Expr::UserOperator {
                    token: spg_sql::ast::SrcToken::NONE,
                    name,
                    left: Some(lhs),
                    right: rhs,
                };
            }
        }
        _ => {}
    }
}

/// Type name `ty` (`vector(3)[]`) with its extension's schema, when it is
/// an extension's and the path does not reach that schema.
pub(crate) fn type_shown(cat: &Catalog, ty: &str) -> Option<String> {
    let (bare, rest) = extension_type(ty)?;
    let schema = hidden_schema(cat, extension_of(bare)?)?;
    let q = spg_sql::keywords::quote;
    Some(alloc::format!("{}.{bare}{rest}", q(schema)))
}

/// Whether `e` applies an extension's operator (a side of it is of an
/// extension's type), whose constants the deparse types as that operator
/// reads them (`h -> 'k'::text`).
pub(crate) fn applies_extension_operator(e: &Expr, cols: &[spg_storage::ColumnSchema]) -> bool {
    let extension_typed = |e: &Expr| {
        crate::describe::describe_expr_type(e, cols)
            .and_then(crate::system_catalog::extension_types::type_of)
            .is_some()
    };
    let mut found = false;
    crate::describe::walk_expr(e, &mut |n| match n {
        Expr::Binary { lhs, rhs, .. } => found |= extension_typed(lhs) || extension_typed(rhs),
        Expr::UserOperator { .. } => found = true,
        _ => {}
    });
    found
}
