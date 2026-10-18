//! `CASE` as PostgreSQL 18.6's deparse writes it, plain and pretty alike:
//! on lines of its own, each `WHEN` and the `ELSE` indented four spaces
//! past the `CASE` and its `END`, a nested `CASE` four more, and a
//! missing `ELSE` written out as a NULL of the result type.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::Expr;

use super::{Ctx, Parent, render_at};

pub(super) fn render(
    operand: Option<&Expr>,
    branches: &[(Expr, Expr)],
    else_branch: Option<&Expr>,
    cx: &Ctx<'_>,
) -> String {
    let depth = cx.case_depth.get();
    let pad = |n: usize| " ".repeat(4 * n);
    cx.case_depth.set(depth + 1);
    let part = |e: &Expr| render_at(e, cx, Parent::Top);
    // a keyword before a part on a line of its own keeps no trailing space
    let after = |kw: &str, text: String| {
        if text.starts_with('\n') {
            format!("{kw}{text}")
        } else {
            format!("{kw} {text}")
        }
    };
    let mut out = format!("\n{}CASE", pad(depth));
    if let Some(o) = operand {
        out.push(' ');
        out.push_str(&part(o));
    }
    for (when, then) in branches {
        let line = format!("WHEN {} THEN", part(when));
        out.push_str(&format!("\n{}{}", pad(depth + 1), after(&line, part(then))));
    }
    let otherwise = match else_branch {
        Some(e) => part(e),
        None => {
            let ty = branches
                .iter()
                .find_map(|(_, then)| crate::describe::describe_expr_type(then, cx.cols))
                .map(crate::system_catalog::pg_data_type_text);
            match ty {
                Some(t) => format!("NULL::{t}"),
                None => String::from("NULL"),
            }
        }
    };
    out.push_str(&format!("\n{}{}", pad(depth + 1), after("ELSE", otherwise)));
    out.push_str(&format!("\n{}END", pad(depth)));
    cx.case_depth.set(depth);
    out
}
