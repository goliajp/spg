//! The coercion PostgreSQL 18.6's deparse shows where an operator joins two
//! numbers of different categories: an integer meeting a numeric is cast to
//! numeric, anything meeting a float to double precision, on the lower side
//! (`m * (2)::numeric`, `(id)::numeric + 1.5`, `r * (2)::double precision`).
//! The integers among themselves, and the floats, have operators of their
//! own and take no cast.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::{BinOp, Expr};
use spg_storage::DataType;

use super::{Ctx, Parent, negative, render_at, typed_literal};

fn category(ty: DataType) -> Option<u8> {
    match ty {
        DataType::SmallInt | DataType::Int | DataType::BigInt => Some(0),
        DataType::Numeric { .. } => Some(1),
        DataType::Real | DataType::Float => Some(2),
        _ => None,
    }
}

/// `lhs op rhs` with the lower side cast, or `None` where nothing is.
pub(super) fn render(lhs: &Expr, op: BinOp, rhs: &Expr, cx: &Ctx<'_>) -> Option<String> {
    use BinOp as B;
    if !matches!(
        op,
        B::Add
            | B::Sub
            | B::Mul
            | B::Div
            | B::Mod
            | B::Eq
            | B::NotEq
            | B::Lt
            | B::LtEq
            | B::Gt
            | B::GtEq
    ) {
        return super::call_args::operator(lhs, op, rhs, cx);
    }
    let category_of = |e: &Expr| match super::call_args::return_type(e, cx) {
        Some(oid) => crate::conversions::regtype_oid_to_name(oid)
            .and_then(crate::conversions::type_name_to_data_type)
            .and_then(category),
        None => crate::describe::describe_expr(e, cx.cols).and_then(|s| category(s.ty)),
    };
    let (Some(l), Some(r)) = (category_of(lhs), category_of(rhs)) else {
        return super::call_args::operator(lhs, op, rhs, cx);
    };
    if l == r {
        return None;
    }
    let target = if l.max(r) == 2 {
        "double precision"
    } else {
        "numeric"
    };
    let side = |e: &Expr, cast: bool, right: bool| match e {
        _ if !cast => render_at(e, cx, super::parens::operand_of(op, right)),
        _ => cast_to(e, target, cx),
    };
    Some(format!(
        "{} {op} {}",
        side(lhs, l < r, false),
        side(rhs, r < l, true)
    ))
}

/// `e` with the implicit conversion to `target` written out.
pub(super) fn cast_to(e: &Expr, target: &str, cx: &Ctx<'_>) -> String {
    match e {
        Expr::Literal(_) => typed_literal(e, Some(target), cx),
        _ if negative(e) => typed_literal(e, Some(target), cx),
        // a domain column goes straight to the target, past its base type
        Expr::Column(_) if cx.pretty => format!("{e}::{target}"),
        Expr::Column(_) => format!("({e})::{target}"),
        _ if cx.pretty => format!("{}::{target}", render_at(e, cx, Parent::Compare)),
        _ => format!("({})::{target}", render_at(e, cx, Parent::Compare)),
    }
}
