//! `(a, b) op ANY (SELECT x, y …)` and `ALL`: the row compared with each row
//! the subquery returns as `(a, b) op (x, y)` is, three-valued.

use alloc::vec::Vec;

use spg_sql::ast::{BinOp, Expr, Literal};
use spg_storage::{ColumnSchema, Row};

use crate::EngineError;

/// The fields of a row constructor.
fn fields(e: &Expr) -> Option<&[Expr]> {
    match e {
        Expr::FunctionCall { name, args, .. } if name.eq_ignore_ascii_case("row") => Some(args),
        _ => None,
    }
}

/// A subquery of another number of columns than the values compared with it.
pub(super) fn refused(columns: usize, values: usize) -> EngineError {
    EngineError::Raised {
        sqlstate: "42601".into(),
        message: spg_sql::ast::subquery_width(columns, values),
    }
}

/// When `expr` is a row constructor: the comparisons of it with `rows`, for
/// `true = ANY (…)` or `ALL`, which `expr` and `op` become.
pub(super) fn comparisons(
    expr: &mut Expr,
    op: &mut BinOp,
    columns: &[ColumnSchema],
    rows: &[Row<'static>],
) -> Option<Result<Vec<Expr>, EngineError>> {
    let row = fields(expr)?.to_vec();
    if columns.len() != row.len() {
        return Some(Err(refused(columns.len(), row.len())));
    }
    let made = (rows.iter())
        .map(|r| {
            let rhs: Vec<Expr> = (r.values.iter())
                .map(|v| super::value_to_literal_expr(v.clone()))
                .collect::<Result<_, _>>()?;
            Ok(spg_sql::ast::row_compare::row_expanded(&row, *op, &rhs)
                .expect("a comparison of rows of one length"))
        })
        .collect();
    *expr = Expr::Literal(Literal::Bool(true));
    *op = BinOp::Eq;
    Some(made)
}
