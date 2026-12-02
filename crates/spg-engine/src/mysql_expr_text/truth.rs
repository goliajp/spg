//! Where a truth value is taken or turned round.

use alloc::string::String;

use spg_sql::ast::{BinOp, Expr, UnOp};
use spg_storage::ColumnSchema;

use super::{binary, op_text, write_expr};

/// The comparison `NOT (a op b)` is, as MySQL rewrites it.
fn negated(op: BinOp) -> Option<BinOp> {
    Some(match op {
        BinOp::Eq => BinOp::NotEq,
        BinOp::NotEq => BinOp::Eq,
        BinOp::Lt => BinOp::GtEq,
        BinOp::GtEq => BinOp::Lt,
        BinOp::Gt => BinOp::LtEq,
        BinOp::LtEq => BinOp::Gt,
        _ => return None,
    })
}

pub(super) fn not(out: &mut String, inner: &Expr, cols: &[ColumnSchema]) {
    match inner {
        Expr::Binary { lhs, op, rhs } if negated(*op).is_some() => {
            let flipped = negated(*op).and_then(op_text).unwrap_or("<>");
            binary(out, lhs, flipped, rhs, cols);
        }
        other if !is_truth(other) => {
            out.push_str("(0 = ");
            write_expr(out, other, cols);
            out.push(')');
        }
        other => {
            out.push_str("(not(");
            write_expr(out, other, cols);
            out.push_str("))");
        }
    }
}

/// Whether `e` answers a truth value and not a number.
fn is_truth(e: &Expr) -> bool {
    match e {
        Expr::Binary { op, .. } => {
            matches!(
                op,
                BinOp::And | BinOp::Or | BinOp::LogicalXor | BinOp::Eq | BinOp::IsNotDistinctFrom
            ) || negated(*op).is_some()
        }
        Expr::Unary { op, .. } => *op == UnOp::Not,
        Expr::FunctionCall { name, .. } => name == "regexp_like",
        Expr::IsNull { .. }
        | Expr::InList { .. }
        | Expr::Like { .. }
        | Expr::BoolTest { .. }
        | Expr::Exists { .. }
        | Expr::InSubquery { .. } => true,
        _ => false,
    }
}

/// `e` where a truth value is taken.
pub(super) fn truth(out: &mut String, e: &Expr, cols: &[ColumnSchema]) {
    if is_truth(e) {
        return write_expr(out, e, cols);
    }
    out.push_str("(0 <> ");
    write_expr(out, e, cols);
    out.push(')');
}
