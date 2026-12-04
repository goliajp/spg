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

/// `(lhs) op (rhs)`; `None` when the rows differ in length or `op` is not a
/// comparison. `=` and the order operators over two or more entries stay
/// one comparison of two `ROW(…)`s, as PostgreSQL keeps them: each entry is
/// evaluated at most once, and the comparison is written back as such
/// (`ROW(a, c) > ROW(1, 2)`; `=` as its own group of equalities). The
/// other operators are their entries' comparisons joined.
#[must_use]
pub fn row_comparison(lhs: &[Expr], op: BinOp, rhs: &[Expr]) -> Option<Expr> {
    if lhs.len() != rhs.len() || lhs.is_empty() {
        return None;
    }
    if lhs.len() > 1 && kept(op) {
        let row = |args: &[Expr]| Expr::FunctionCall {
            syntax: super::CallSyntax::Written,
            name: alloc::string::String::from("row"),
            args: args.to_vec(),
        };
        return Some(Expr::Binary {
            lhs: Box::new(row(lhs)),
            op,
            rhs: Box::new(row(rhs)),
        });
    }
    row_expanded(lhs, op, rhs)
}

fn kept(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::Eq | BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq
    )
}

fn row_entries(e: &Expr) -> Option<&[Expr]> {
    match e {
        Expr::FunctionCall { name, args, .. }
            if name.eq_ignore_ascii_case("row") && !args.iter().any(is_row_star) =>
        {
            Some(args)
        }
        _ => None,
    }
}

/// The two rows and the operator of a comparison [`row_comparison`] keeps
/// whole: `=` or an order operator between two `ROW(…)`s of one length.
#[must_use]
pub fn row_comparison_parts(e: &Expr) -> Option<(&[Expr], BinOp, &[Expr])> {
    let Expr::Binary { lhs, op, rhs } = e else {
        return None;
    };
    row_comparison_sides(lhs, *op, rhs)
}

/// [`row_comparison_parts`] of `lhs op rhs`.
#[must_use]
pub fn row_comparison_sides<'a>(
    lhs: &'a Expr,
    op: BinOp,
    rhs: &'a Expr,
) -> Option<(&'a [Expr], BinOp, &'a [Expr])> {
    let (l, r) = (row_entries(lhs)?, row_entries(rhs)?);
    (kept(op) && l.len() == r.len() && l.len() > 1).then_some((l, op, r))
}

/// A comparison [`row_comparison`] keeps whole, as its entries' comparisons
/// (`a > 1 OR (a = 1 AND c > 2)`), which read an entry more than once.
#[must_use]
pub fn row_comparison_expanded(e: &Expr) -> Option<Expr> {
    let (l, op, r) = row_comparison_parts(e)?;
    row_expanded(l, op, r)
}

/// `(lhs) op (rhs)` as its entries' comparisons joined, whatever `op`.
#[must_use]
pub fn row_expanded(lhs: &[Expr], op: BinOp, rhs: &[Expr]) -> Option<Expr> {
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
