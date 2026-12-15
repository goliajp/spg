//! AND and OR beside a constant, as PostgreSQL's planner simplifies them.

use spg_sql::ast::{BinOp, Expr, Literal, UnOp};

use super::Decided;

/// `x AND false` is false and `x OR true` true without reading `x`, as
/// PostgreSQL simplifies them before planning, when `x` is a predicate (a
/// non-boolean `x` is PostgreSQL's type error, which must still be raised).
/// A comparison of two literals that are not strings, which reads no
/// collation, folds to its answer first.
///
/// Under [`Decided::Keep`] only a literal beside the constant is absorbed: the
/// side a constant decides is dropped once the statement has passed analysis.
pub(super) fn simplify(e: &Expr, mysql: bool, drop: Decided) -> Option<Expr> {
    let truth = |x: &Expr| match x {
        Expr::Literal(Literal::Bool(b)) => Some(*b),
        _ => None,
    };
    let constant = |b: bool| Some(Expr::Literal(Literal::Bool(b)));
    match e {
        Expr::Unary {
            op: UnOp::Not,
            expr,
        } => truth(expr).and_then(|b| constant(!b)),
        Expr::Binary { lhs, op, rhs } => match (op, truth(lhs), truth(rhs)) {
            (BinOp::And | BinOp::Or, Some(b), _)
                if droppable(rhs, mysql, drop) && b == (*op == BinOp::Or) =>
            {
                constant(b)
            }
            (BinOp::And | BinOp::Or, _, Some(b))
                if droppable(lhs, mysql, drop) && b == (*op == BinOp::Or) =>
            {
                constant(b)
            }
            _ if is_comparison(*op) && plain_literal(lhs) && plain_literal(rhs) => {
                super::evaluate(e, mysql)
            }
            _ => None,
        },
        _ => None,
    }
}

/// Whether `e` may be dropped beside a constant that decides its connective.
pub(super) fn droppable(e: &Expr, mysql: bool, drop: Decided) -> bool {
    match drop {
        Decided::Keep => matches!(e, Expr::Literal(Literal::Bool(_))),
        Decided::Drop => absorbable(e, mysql),
    }
}

/// Whether `e` holds an AND or OR a constant decides beside a side that is
/// not a literal: what [`Decided::Drop`] would drop and [`Decided::Keep`] kept.
pub(super) fn decides_a_side(e: &Expr) -> bool {
    match e {
        Expr::Binary { lhs, op, rhs } => {
            let decides =
                |x: &Expr| matches!(x, Expr::Literal(Literal::Bool(b)) if *b == (*op == BinOp::Or));
            (matches!(op, BinOp::And | BinOp::Or) && (decides(lhs) || decides(rhs)))
                || decides_a_side(lhs)
                || decides_a_side(rhs)
        }
        // the nodes `children_mut` descends into
        Expr::Unary { expr, .. } | Expr::Cast { expr, .. } | Expr::IsNull { expr, .. } => {
            decides_a_side(expr)
        }
        Expr::Like { expr, pattern, .. } => decides_a_side(expr) || decides_a_side(pattern),
        Expr::InList { expr, list, .. } => decides_a_side(expr) || list.iter().any(decides_a_side),
        _ => false,
    }
}

/// A predicate a constant beside it may absorb: boolean by its shape, and
/// not a constant left unfolded (that one raises, as PostgreSQL's planner
/// raises folding it).
fn absorbable(e: &Expr, mysql: bool) -> bool {
    matches!(e, Expr::Literal(Literal::Bool(_)))
        || (predicate(e)
            && !crate::eval::compiled::constant_expr(e)
            && (!mysql || !crate::mysql_number_reads::hex_marks::contains(e)))
}

/// An expression that is a boolean by its shape.
fn predicate(e: &Expr) -> bool {
    match e {
        Expr::Literal(Literal::Bool(_)) => true,
        Expr::Binary { op, .. } => is_comparison(*op) || matches!(op, BinOp::And | BinOp::Or),
        Expr::Unary { op: UnOp::Not, .. } => true,
        Expr::IsNull { .. } | Expr::InList { .. } | Expr::Like { .. } | Expr::Exists { .. } => true,
        _ => false,
    }
}

fn is_comparison(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::Eq
            | BinOp::NotEq
            | BinOp::Lt
            | BinOp::LtEq
            | BinOp::Gt
            | BinOp::GtEq
            | BinOp::IsDistinctFrom
            | BinOp::IsNotDistinctFrom
    )
}

/// A literal whose comparison reads no collation and no session.
fn plain_literal(e: &Expr) -> bool {
    matches!(
        e,
        Expr::Literal(
            Literal::Integer(_) | Literal::Float(_) | Literal::Numeric { .. } | Literal::Bool(_)
        )
    )
}
