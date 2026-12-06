use alloc::boxed::Box;
use alloc::string::String;

use crate::ast::{CastTarget, Expr, Literal, SelectItem, SelectStatement};

/// Both inputs of a set operation were unknown, so the result of this
/// pair is text when a subsequent operation reads it.
pub(super) fn bind_pair(head: &mut SelectStatement, peer: &SelectStatement) {
    if !head.items.iter().chain(&peer.items).all(is_expression) || !peer.unions.is_empty() {
        return;
    }
    for (left, right) in head.items.iter_mut().zip(&peer.items) {
        if is_unknown(left) && is_unknown(right) {
            as_text(left);
        }
    }
}

/// A VALUES column resolves across every tuple at once.
pub(super) fn bind_values(head: &mut SelectStatement) {
    for (i, item) in head.items.iter_mut().enumerate() {
        if is_unknown(item)
            && head
                .unions
                .iter()
                .all(|(_, row)| row.items.get(i).is_some_and(is_unknown))
        {
            as_text(item);
        }
    }
}

fn is_expression(item: &SelectItem) -> bool {
    matches!(item, SelectItem::Expr { .. })
}

fn is_unknown(item: &SelectItem) -> bool {
    matches!(
        item,
        SelectItem::Expr {
            expr: Expr::Literal(Literal::String(_) | Literal::Null),
            ..
        }
    )
}

fn as_text(item: &mut SelectItem) {
    let SelectItem::Expr { expr, alias } = item else {
        unreachable!("untyped select item is an expression")
    };
    *expr = Expr::Cast {
        expr: Box::new(core::mem::replace(expr, Expr::Literal(Literal::Null))),
        target: CastTarget::Text,
    };
    alias.get_or_insert_with(|| String::from("?column?"));
}
