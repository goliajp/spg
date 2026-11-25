//! A row constructor's `t.*` entry, and the comparison of two rows as the
//! conjunction (or lexicographic chain) of their entries'.

use alloc::boxed::Box;

use super::{BinOp, Expr};

/// The call a row constructor's `t.*` entry is marked as until `t`'s
/// columns are known (the name a select item's `(x).*` is marked with).
pub const ROW_STAR: &str = "__record_expand";

/// Whether `e` is a row constructor's `t.*` entry not yet expanded.
#[must_use]
pub fn is_row_star(e: &Expr) -> bool {
    matches!(e, Expr::FunctionCall { name, args, .. } if name == ROW_STAR && args.len() == 1)
}

/// `(lhs) op (rhs)` entry by entry; `None` when the rows differ in length
/// or `op` is not a comparison.
#[must_use]
pub fn row_comparison(lhs: &[Expr], op: BinOp, rhs: &[Expr]) -> Option<Expr> {
    if lhs.len() != rhs.len() || lhs.is_empty() {
        return None;
    }
    Some(match op {
        BinOp::Eq => row_eq(lhs, rhs),
        // any pair unequal, as PostgreSQL writes it: `((a <> 1) OR (c <> 2))`
        BinOp::NotEq => chain(lhs, rhs, BinOp::NotEq, BinOp::Or),
        BinOp::IsDistinctFrom => chain(lhs, rhs, BinOp::IsDistinctFrom, BinOp::Or),
        // no pair distinct: `NOT ((a IS DISTINCT FROM 1) OR …)`, as PostgreSQL writes it
        BinOp::IsNotDistinctFrom => Expr::Unary {
            op: super::UnOp::Not,
            expr: Box::new(chain(lhs, rhs, BinOp::IsDistinctFrom, BinOp::Or)),
        },
        BinOp::Lt => row_lex(lhs, rhs, BinOp::Lt, BinOp::Lt),
        BinOp::LtEq => row_lex(lhs, rhs, BinOp::Lt, BinOp::LtEq),
        BinOp::Gt => row_lex(lhs, rhs, BinOp::Gt, BinOp::Gt),
        BinOp::GtEq => row_lex(lhs, rhs, BinOp::Gt, BinOp::GtEq),
        _ => return None,
    })
}

fn pair(l: &Expr, op: BinOp, r: &Expr) -> Expr {
    Expr::Binary {
        lhs: Box::new(l.clone()),
        op,
        rhs: Box::new(r.clone()),
    }
}

fn row_eq(lhs: &[Expr], rhs: &[Expr]) -> Expr {
    chain(lhs, rhs, BinOp::Eq, BinOp::And)
}

/// Each pair compared by `op`, the comparisons joined by `join`.
fn chain(lhs: &[Expr], rhs: &[Expr], op: BinOp, join: BinOp) -> Expr {
    let mut it = lhs.iter().zip(rhs).map(|(l, r)| pair(l, op, r));
    let first = it.next().expect("rows are not empty");
    it.fold(first, |acc, e| Expr::Binary {
        lhs: Box::new(acc),
        op: join,
        rhs: Box::new(e),
    })
}

/// Lexicographic `(a, b) OP (c, d)`: `a STRICT c OR (a = c AND (b OP d))`.
fn row_lex(lhs: &[Expr], rhs: &[Expr], strict: BinOp, last: BinOp) -> Expr {
    if lhs.len() == 1 {
        return pair(&lhs[0], last, &rhs[0]);
    }
    Expr::Binary {
        lhs: Box::new(pair(&lhs[0], strict, &rhs[0])),
        op: BinOp::Or,
        rhs: Box::new(Expr::Binary {
            lhs: Box::new(pair(&lhs[0], BinOp::Eq, &rhs[0])),
            op: BinOp::And,
            rhs: Box::new(row_lex(&lhs[1..], &rhs[1..], strict, last)),
        }),
    }
}

/// The refusal of a subquery with another number of columns than the values
/// it is compared with.
#[must_use]
pub fn subquery_width(columns: usize, values: usize) -> alloc::string::String {
    let many = if columns > values { "many" } else { "few" };
    alloc::format!("subquery has too {many} columns")
}
