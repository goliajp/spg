//! A comparison of two rows as PostgreSQL 18.6 prints it: an order
//! operator whole (`ROW(a, c) > ROW(1, 2)`, each literal typed against its
//! pair), `=` as its entries' equalities in a group of their own
//! (`((a = 1) AND (c = 2))`, never merged into an enclosing AND).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, Expr};

use super::{Ctx, Parent, literal_type, render_at, side, wrap};

pub(super) fn render(e: &Expr, cx: &Ctx<'_>, parent: Parent) -> Option<String> {
    let (l, op, r) = spg_sql::ast::row_compare::row_comparison_parts(e)?;
    if op == BinOp::Eq {
        return Some(render_at(
            &spg_sql::ast::row_compare::row_expanded(l, op, r)?,
            cx,
            parent,
        ));
    }
    let untyped = crate::eval::is_unknown_string_literal;
    let (mut ls, mut rs) = (Vec::new(), Vec::new());
    for (a, b) in l.iter().zip(r) {
        let ty = if untyped(a) && untyped(b) {
            Some(String::from("text"))
        } else {
            literal_type(a, cx).or_else(|| literal_type(b, cx))
        };
        ls.push(side(a, ty.as_deref(), cx, Parent::Top));
        rs.push(side(b, ty.as_deref(), cx, Parent::Top));
    }
    let body = format!("ROW({}) {op} ROW({})", ls.join(", "), rs.join(", "));
    Some(wrap(body, cx, e, parent))
}
