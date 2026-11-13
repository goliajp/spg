//! The parentheses PostgreSQL 18.6's deparse puts around a node, decided
//! by what encloses it.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::{BinOp, Expr, UnOp};

use super::{Ctx, operators};

/// What encloses the node, which decides the pretty form's parentheses
/// (measured on 18.6; the plain form parenthesises everything):
/// ```text
///   (c OR b > 1) AND a <> 'q'::text     OR under AND keeps them
///   c AND e OR b > 1                    AND under OR does not
///   (b + d * 2) > 3                     an operator under a comparison does
///   (b + 1) * 2                         and under a tighter operator
///   NOT b > 0                           a comparison under NOT does not
///   (a = ANY (ARRAY['x'])) OR b IS NULL  an ANY under a connective does
/// ```
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Parent {
    /// The whole predicate — PG's pretty form wraps nothing here.
    Top,
    And,
    Or,
    Not,
    /// `=`, `<>`, `<`, `~~` — a comparison, whose operator operands PG
    /// parenthesises whatever the precedence says.
    Compare,
    /// `||`, whose operands PostgreSQL leaves bare unless they are operators.
    Concat,
    /// An operand of another operator, by that operator's precedence and
    /// whether it stands on the right: `b + d * 2`, `(b + 1) * 2`, `a - (b - c)`.
    Operand(u8, bool),
}

/// What an operand of `op` sits in, on the left or the right.
pub(super) fn operand_of(op: BinOp, right: bool) -> Parent {
    match precedence(op) {
        0 => Parent::Compare,
        prec => Parent::Operand(prec, right),
    }
}

/// How tightly an operator binds, PostgreSQL's order: `* / %`, then `+ -`,
/// then every other operator, then the comparisons.
pub(super) fn precedence(op: BinOp) -> u8 {
    match op {
        BinOp::Mul | BinOp::Div | BinOp::Mod => 3,
        BinOp::Add | BinOp::Sub => 2,
        BinOp::Eq
        | BinOp::NotEq
        | BinOp::Lt
        | BinOp::LtEq
        | BinOp::Gt
        | BinOp::GtEq
        | BinOp::And
        | BinOp::Or
        | BinOp::IsDistinctFrom
        | BinOp::IsNotDistinctFrom => 0,
        _ => 1,
    }
}

/// Whether `e` needs a pair of parentheses inside `parent`, in the pretty form.
fn needs_parens(e: &Expr, parent: Parent) -> bool {
    match parent {
        Parent::Top => false,
        Parent::And => matches!(e, Expr::Binary { op: BinOp::Or, .. }) || is_any_all(e),
        Parent::Or => is_any_all(e),
        Parent::Not => {
            matches!(
                e,
                Expr::Binary {
                    op: BinOp::And | BinOp::Or,
                    ..
                } | Expr::Unary { op: UnOp::Not, .. }
            ) || is_any_all(e)
        }
        // a cast is compound exactly when what it casts is:
        // `a::text = t` against `((a + b)::text) = t`
        Parent::Compare => match e {
            Expr::Cast { expr, .. } => {
                matches!(expr.as_ref(), Expr::Binary { .. } | Expr::Unary { .. })
            }
            other => {
                matches!(other, Expr::Binary { .. } | Expr::Unary { .. })
                    || operators::is_operator_call(other)
            }
        },
        Parent::Concat => matches!(e, Expr::Binary { .. } | Expr::Unary { .. }),
        // arithmetic inside arithmetic by precedence, any other operator
        // and a unary minus always
        Parent::Operand(prec, right) => match e {
            Expr::Binary { op, .. } if prec >= 2 && precedence(*op) >= 2 => {
                precedence(*op) < prec || (right && precedence(*op) == prec)
            }
            Expr::Binary { .. } | Expr::Unary { .. } => true,
            other => operators::is_operator_call(other),
        },
    }
}

/// An `= ANY (ARRAY[…])` however written, parenthesised under a connective.
fn is_any_all(e: &Expr) -> bool {
    match e {
        Expr::AnyAll { .. } => true,
        Expr::InList { list, .. } => list.len() > 1,
        _ => false,
    }
}

/// `body` wrapped only where the form asks for it.
pub(super) fn wrap(body: String, cx: &Ctx<'_>, e: &Expr, parent: Parent) -> String {
    if cx.pretty && !needs_parens(e, parent) {
        body
    } else {
        format!("({body})")
    }
}
