//! An operator written `OPERATOR(s.op)`, as a definition names an
//! extension's operator where the search path does not reach it: each side
//! as the deparse prints it, and a string constant beside an extension's
//! value as the type PostgreSQL 18.6 resolves it to: `text` for hstore's
//! `->` and `?`, `text[]` for its `?|` and `?&`, else the other side's type
//! (`'"a"=>"1"'::public.hstore`, `'[1]'::public.vector`).

use alloc::format;
use alloc::string::String;

use spg_sql::ast::{BinOp, Expr, Literal};
use spg_storage::{DataType, Value};

use super::super::{Ctx, Parent, render_at};

/// Whether `l op r` is an extension's operator: a side is of its type
/// (an array's operators are the built-in ones).
fn of_extension(l: &Expr, r: &Expr, cx: &Ctx<'_>) -> bool {
    [l, r].iter().any(|e| {
        crate::describe::describe_expr_type(e, cx.cols)
            .and_then(crate::system_catalog::extension_types::type_of)
            .is_some()
    })
}

/// `e`'s body when it is an extension's operator: written `OPERATOR(s.op)`,
/// or one the path reaches.
pub(super) fn render_node(e: &Expr, cx: &Ctx<'_>) -> Option<String> {
    match e {
        Expr::UserOperator {
            name,
            left: Some(l),
            right,
            ..
        } => Some(render(name, l, right, cx)),
        Expr::Binary { lhs, op, rhs }
            if !matches!(op, BinOp::And | BinOp::Or) && of_extension(lhs, rhs, cx) =>
        {
            Some(render(&format!("{op}"), lhs, rhs, cx))
        }
        _ => None,
    }
}

/// `left op right`'s body, `op` named by key `name`.
fn render(name: &str, left: &Expr, right: &Expr, cx: &Ctx<'_>) -> String {
    let op = match name.split_once(spg_sql::namespace::SEP) {
        Some((schema, op)) => format!("OPERATOR({}.{op})", spg_sql::keywords::quote(schema)),
        None => String::from(name),
    };
    let sym = spg_sql::namespace::bare_of(name);
    let l = side(left, right, sym, false, cx);
    let r = side(right, left, sym, true, cx);
    format!("{l} {op} {r}")
}

fn side(e: &Expr, other: &Expr, sym: &str, is_right: bool, cx: &Ctx<'_>) -> String {
    let Expr::Literal(Literal::String(lit)) = e else {
        return render_at(e, cx, Parent::Compare);
    };
    let Some(other_ty) = crate::describe::describe_expr_type(other, cx.cols)
        .filter(|t| crate::system_catalog::extension_types::type_of(*t).is_some())
    else {
        return render_at(e, cx, Parent::Compare);
    };
    let hstore_key = is_right && other_ty == DataType::Hstore;
    let (ty, name) = match sym {
        "->" | "?" if hstore_key => (DataType::Text, String::from("text")),
        "?|" | "?&" if hstore_key => (DataType::TextArray, String::from("text[]")),
        _ => {
            let bare = crate::system_catalog::extension_types::type_of(other_ty).unwrap_or("");
            let shown = cx
                .cat
                .and_then(|c| crate::ddl::extension_names::type_shown(c, bare));
            (other_ty, shown.unwrap_or_else(|| String::from(bare)))
        }
    };
    let value = crate::conversions::coerce_value(Value::text(lit.clone()), ty, "", 0);
    let text = value.map_or_else(|_| lit.clone(), |v| crate::eval::value_to_text(&v));
    format!("'{}'::{name}", text.replace('\'', "''"))
}
