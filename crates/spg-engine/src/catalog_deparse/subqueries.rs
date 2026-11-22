//! A view's subqueries as PostgreSQL 18.6's deparse lays them out: each a
//! query of its own, its lines indented eight more than the query around
//! it (`( SELECT max(b1.y) AS max\n           FROM b1`), an `EXISTS` and an
//! `IN` parenthesised as an operand.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::{Expr, SelectStatement};

use super::{Ctx, Parent, render_at};

/// `e` laid out when it is a subquery of a view's expression.
pub(super) fn render(e: &Expr, cx: &Ctx<'_>, parent: Parent) -> Option<String> {
    let cat = cx.view?;
    let body = |s: &SelectStatement| {
        crate::eval::functions::viewdef::sub_select_text(s, cat, cx.cat, cx.pretty, true)
            .map(|t| t.replace('\n', "\n        "))
    };
    let operand = |text: String| match (cx.pretty, parent) {
        (true, Parent::Top | Parent::And | Parent::Or) => text,
        _ => format!("({text})"),
    };
    Some(match e {
        Expr::ScalarSubquery(s) => format!("({})", body(s)?),
        Expr::Exists { subquery, negated } => {
            let exists = format!("EXISTS ({})", body(subquery)?);
            match negated {
                true => operand(format!("NOT {}", operand(exists))),
                false => operand(exists),
            }
        }
        Expr::InSubquery {
            expr,
            subquery,
            negated,
        } => {
            let within = format!(
                "{} IN ({})",
                render_at(expr, cx, Parent::Compare),
                body(subquery)?
            );
            // `NOT IN` is the negation of the IN, in a pair of its own
            match negated {
                true => operand(format!("NOT ({within})")),
                false => operand(within),
            }
        }
        _ => return None,
    })
}
