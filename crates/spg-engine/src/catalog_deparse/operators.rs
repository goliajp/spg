//! The operators the parser keeps as calls (`x ^ 2` is `power`, `s ~ 'a'`
//! is `regexp_like`, `s ^@ 'a'` is `starts_with`), printed back as the
//! operators PostgreSQL 18.6's deparse shows: `(x ^ (2)::double precision)`,
//! `(s ~ 'a'::text)`, `(s !~* 'a'::text)`.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::{CallSyntax, Expr};
use spg_storage::DataType;

use super::{Ctx, Parent, render_at, typed_literal};

/// A call written as one of these operators.
pub(crate) fn is_operator_call(e: &Expr) -> bool {
    matches!(e, Expr::FunctionCall { syntax: CallSyntax::Operator, name, .. }
        if matches!(name.as_str(), "power" | "regexp_like" | "starts_with"))
}

/// The operator text of `e` and the call it prints, a `!~` folded back from
/// the `NOT` it lowers onto; a written `NOT (a ~ b)` stays a `NOT`, and
/// anything else is `None`.
pub(super) fn render_node<'e>(e: &'e Expr, cx: &Ctx<'_>) -> Option<(String, &'e Expr)> {
    match e {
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
    let Expr::FunctionCall {
        syntax: CallSyntax::Operator | CallSyntax::NegatedOperator,
        name,
        args,
    } = e
    else {
        return None;
    };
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
        _ => return None,
    })
}

fn text_side(e: &Expr, cx: &Ctx<'_>) -> String {
    match e {
        Expr::Literal(_) => typed_literal(e, Some("text"), cx),
        _ => render_at(e, cx, Parent::Compare),
    }
}
