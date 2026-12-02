//! AND and OR beside a constant, as PostgreSQL's planner simplifies them.

use spg_sql::ast::{BinOp, Expr, Literal, UnOp};

/// `x AND false` is false and `x OR true` true without reading `x`, as
/// PostgreSQL simplifies them before planning, when `x` is a predicate (a
/// non-boolean `x` is PostgreSQL's type error, which must still be raised).
/// A comparison of two literals that are not strings, which reads no
/// collation, folds to its answer first.
pub(super) fn simplify(e: &Expr, mysql: bool) -> Option<Expr> {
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
            (BinOp::And | BinOp::Or, Some(b), _) if absorbable(rhs) && b == (*op == BinOp::Or) => {
                constant(b)
            }
            (BinOp::And | BinOp::Or, _, Some(b)) if absorbable(lhs) && b == (*op == BinOp::Or) => {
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

/// A predicate a constant beside it may absorb: boolean by its shape, and
/// not a constant left unfolded (that one raises, as PostgreSQL's planner
/// raises folding it).
pub(super) fn absorbable(e: &Expr) -> bool {
    matches!(e, Expr::Literal(Literal::Bool(_)))
        || (predicate(e) && !crate::eval::compiled::constant_expr(e))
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
