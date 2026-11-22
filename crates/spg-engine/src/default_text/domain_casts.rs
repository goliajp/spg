//! Domains in a column default as PostgreSQL 18.6 writes them: a string
//! constant cast to a domain is first a constant of the domain's base type
//! (`(6)::di`, `('x'::text)::dt`), and a domain value an operator or a
//! function takes is cast back to its base type (`(((3)::di)::integer + 1)`).

use alloc::boxed::Box;
use alloc::string::String;

use spg_sql::ast::{CastTarget, Expr, Literal};
use spg_storage::{Catalog, ColumnSchema, DataType};

/// Rewrite `col`'s deparsed default where a domain appears in it.
pub(crate) fn retype(col: &mut ColumnSchema, cat: &Catalog) {
    let Some(mut e) =
        (col.default_text.as_deref()).and_then(|t| spg_sql::parser::parse_expression(t).ok())
    else {
        return;
    };
    let mut changed = false;
    walk(&mut e, cat, false, &mut changed);
    if changed {
        col.default_text = Some(super::nested(&e));
    }
}

/// The base type of the domain a cast names.
fn domain_base(target: &CastTarget, cat: &Catalog) -> Option<DataType> {
    let CastTarget::Named(n) = target else {
        return None;
    };
    let key = cat.user_type_key(n)?;
    cat.domain_types().get(&key).map(|d| d.base_type)
}

/// `operand`: `e` is what an operator or a function takes.
fn walk(e: &mut Expr, cat: &Catalog, operand: bool, changed: &mut bool) {
    match e {
        Expr::Cast { expr, target } => {
            let base = domain_base(target, cat);
            if let (Some(base), Expr::Literal(Literal::String(s))) = (base, expr.as_ref()) {
                let constant = super::constant(&super::shown(s, base), base);
                if let Ok(c) = spg_sql::parser::parse_expression(&constant) {
                    **expr = c;
                    *changed = true;
                }
            } else {
                walk(expr, cat, false, changed);
            }
            if let (Some(base), true) = (base, operand) {
                let inner = core::mem::replace(e, Expr::Literal(Literal::Null));
                *e = Expr::Cast {
                    expr: Box::new(inner),
                    target: CastTarget::Named(super::type_name(base)),
                };
                *changed = true;
            }
        }
        Expr::Binary { lhs, rhs, .. } => {
            walk(lhs, cat, true, changed);
            walk(rhs, cat, true, changed);
        }
        Expr::Unary { expr, .. } => walk(expr, cat, true, changed),
        Expr::FunctionCall { name, args, .. } if name != "row" => {
            for a in args {
                walk(a, cat, true, changed);
            }
        }
        _ => {}
    }
}

/// A cast of a cast (a domain value back to its base type), the outer type
/// named as PostgreSQL names it: `((3)::di)::integer`.
pub(super) fn cast_of_cast(e: &Expr, inner: &Expr, target: &CastTarget) -> String {
    let ty = crate::describe::describe_expr_type(e, &[]);
    let name = ty.map_or_else(|| alloc::format!("{target}"), super::type_name);
    alloc::format!("({})::{name}", super::nested(inner))
}
