//! The operators the parser keeps as calls (`x ^ 2` is `power`, `s ~ 'a'`
//! is `regexp_like`, `s ^@ 'a'` is `starts_with`, `s SIMILAR TO 'a'` is
//! `__similar_to`), printed back as PostgreSQL 18.6's deparse shows them:
//! `(x ^ (2)::double precision)`, `(s !~* 'a'::text)`,
//! `(s ~ similar_to_escape('a'::text))`.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::{CallSyntax, Expr};
use spg_storage::DataType;

use super::{Ctx, Parent, render_at, typed_literal};

mod user_operator;

/// A call written as one of these operators.
pub(crate) fn is_operator_call(e: &Expr) -> bool {
    matches!(e, Expr::FunctionCall { syntax, name, .. } if name == "__similar_to"
        || (*syntax == CallSyntax::Operator
            && matches!(name.as_str(), "power" | "regexp_like" | "starts_with")))
}

/// The operator text of `e` and the call it prints, a `!~` folded back from
/// the `NOT` it lowers onto; a written `NOT (a ~ b)` stays a `NOT`, and
/// anything else is `None`.
/// `OPERATOR(pg_catalog.op)` shown as the built-in it names (`(j -> 'a'::text)`).
pub(super) fn catalog_spelling(e: &Expr, cx: &Ctx<'_>, parent: super::Parent) -> Option<String> {
    let Expr::UserOperator {
        name, left, right, ..
    } = e
    else {
        return None;
    };
    let b =
        crate::user_operators::extension_spelling::catalog_builtin(name, left.as_deref(), right)?;
    Some(super::render_at(&b, cx, parent))
}

pub(super) fn render_node<'e>(e: &'e Expr, cx: &Ctx<'_>) -> Option<(String, &'e Expr)> {
    if let Some(body) = user_operator::render_node(e, cx) {
        return Some((body, e));
    }
    match e {
        // a time is negated as the interval it implicitly casts to
        Expr::Unary {
            op: spg_sql::ast::UnOp::Neg,
            expr,
        } if crate::describe::describe_expr_type(expr, cx.cols) == Some(DataType::Time) => Some((
            alloc::format!("- ({})::interval", super::render(expr, cx)),
            e,
        )),
        // a minus over anything but a number literal, its operand as it reads
        Expr::Unary {
            op: spg_sql::ast::UnOp::Neg,
            expr,
        } if crate::default_text::negative_constant(expr).is_none() => Some((
            alloc::format!("- {}", super::render_at(expr, cx, Parent::Compare)),
            e,
        )),
        Expr::Unary {
            op: spg_sql::ast::UnOp::Not,
            expr,
        } if matches!(
            **expr,
            Expr::FunctionCall {
                syntax: CallSyntax::NegatedOperator,
                ..
            }
        ) =>
        {
            Some((render(expr, true, cx)?, expr))
        }
        e => Some((render(e, false, cx)?, e)),
    }
}

fn render(e: &Expr, negated: bool, cx: &Ctx<'_>) -> Option<String> {
    let Expr::FunctionCall { syntax, name, args } = e else {
        return None;
    };
    // a view stored before SIMILAR TO lowered as an operator spells it as a call
    let operator = matches!(syntax, CallSyntax::Operator | CallSyntax::NegatedOperator);
    if !operator && name != "__similar_to" {
        return None;
    }
    Some(match (name.as_str(), args.as_slice(), negated) {
        ("power", [l, r], false) => {
            let ty = |e: &Expr| crate::describe::describe_expr(e, cx.cols).map(|c| c.ty);
            let float = |t: Option<DataType>| matches!(t, Some(DataType::Float | DataType::Real));
            let numeric = |t: Option<DataType>| matches!(t, Some(DataType::Numeric { .. }));
            let (tl, tr) = (ty(l), ty(r));
            let target = if !float(tl) && !float(tr) && (numeric(tl) || numeric(tr)) {
                "numeric"
            } else {
                "double precision"
            };
            let side = |e: &Expr, t: Option<DataType>| {
                let fits = if target == "numeric" {
                    numeric(t)
                } else {
                    matches!(t, Some(DataType::Float))
                };
                match e {
                    _ if fits => render_at(e, cx, Parent::Compare),
                    Expr::Literal(_) => typed_literal(e, Some(target), cx),
                    _ if super::negative(e) => typed_literal(e, Some(target), cx),
                    _ if cx.pretty => format!("{}::{target}", render_at(e, cx, Parent::Compare)),
                    _ => format!("({})::{target}", render_at(e, cx, Parent::Compare)),
                }
            };
            format!("{} ^ {}", side(l, tl), side(r, tr))
        }
        ("regexp_like", [l, r, rest @ ..], _) if rest.len() <= 1 => {
            let op = match (negated, rest.is_empty()) {
                (false, true) => "~",
                (false, false) => "~*",
                (true, true) => "!~",
                (true, false) => "!~*",
            };
            format!("{} {op} {}", text_side(l, cx), text_side(r, cx))
        }
        ("starts_with", [l, r], false) => format!("{} ^@ {}", text_side(l, cx), text_side(r, cx)),
        ("__similar_to", [l, rest @ ..], _) if matches!(rest.len(), 1 | 2) => {
            let not = if negated { "!" } else { "" };
            let escape: alloc::vec::Vec<String> = rest.iter().map(|e| text_side(e, cx)).collect();
            let escape = escape.join(", ");
            format!("{} {not}~ similar_to_escape({escape})", text_side(l, cx))
        }
        _ => return None,
    })
}

/// A side of a text operator: a varchar reaches it as text (`(v)::text ~ 'x'::text`).
fn text_side(e: &Expr, cx: &Ctx<'_>) -> String {
    match e {
        Expr::Literal(_) => typed_literal(e, Some("text"), cx),
        _ => super::operand_at(e, cx, Parent::Compare),
    }
}
