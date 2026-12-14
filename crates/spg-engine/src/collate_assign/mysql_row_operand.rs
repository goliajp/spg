//! A row constructor where MySQL wants one value. MySQL takes `(a, b)` and
//! `ROW(a, b)` as an operand of a comparison or `<=>` whose other operand is
//! a row too, or inside such a row; anywhere else (a select item, `NOT`,
//! `AND`, `IS TRUE`, arithmetic) it refuses the statement before reading a
//! row, on both protocols: "Operand should contain 1 column(s)", errno 1241.
//! PostgreSQL makes such a row a record value.

use alloc::collections::BTreeSet;

use spg_sql::ast::{BinOp, Expr, SelectStatement, Statement};
use spg_sql::parser::mysql_row_operand::ROW_OPERAND;

use crate::EngineError;

fn is_row(e: &Expr) -> bool {
    matches!(e, Expr::FunctionCall { name, .. } if name == "row")
}

fn at(e: &Expr) -> usize {
    core::ptr::from_ref(e) as usize
}

/// Refuse `select` when one of its expressions, or a subquery's, holds a
/// row where one value is wanted.
pub(crate) fn check(select: &SelectStatement) -> Result<(), EngineError> {
    check_all(crate::eval::mysql_select_expressions(select))
}

/// The same refusal for an UPDATE's SET and WHERE and a DELETE's WHERE,
/// before a row changes.
pub(crate) fn check_write(stmt: &Statement) -> Result<(), EngineError> {
    match stmt {
        Statement::Update(u) => check_all(u.assignments.iter().map(|(_, e)| e).chain(&u.where_)),
        Statement::Delete(d) => check_all(d.where_.iter()),
        _ => Ok(()),
    }
}

fn check_all<'a>(exprs: impl Iterator<Item = &'a Expr>) -> Result<(), EngineError> {
    if crate::replay_mode::older_release() {
        return Ok(());
    }
    for expr in exprs {
        // the rows a comparison of rows holds, met before them in the walk
        let mut taken = BTreeSet::new();
        expr.for_each_node(
            &mut |node| {
                match node {
                    Expr::Binary { lhs, op, rhs }
                        if matches!(
                            op,
                            BinOp::Eq
                                | BinOp::NotEq
                                | BinOp::Lt
                                | BinOp::LtEq
                                | BinOp::Gt
                                | BinOp::GtEq
                                | BinOp::IsNotDistinctFrom
                        ) && is_row(lhs)
                            && is_row(rhs) =>
                    {
                        taken.extend([at(lhs), at(rhs)]);
                    }
                    Expr::AnyAll { expr, .. } if is_row(expr) => {
                        taken.insert(at(expr));
                    }
                    Expr::FunctionCall { args, .. } if is_row(node) => {
                        if !taken.contains(&at(node)) {
                            return Err(refused());
                        }
                        taken.extend(args.iter().filter(|a| is_row(a)).map(at));
                    }
                    _ => {}
                }
                Ok(())
            },
            &mut check,
        )?;
    }
    Ok(())
}

fn refused() -> EngineError {
    EngineError::Raised {
        sqlstate: "21000".into(),
        message: ROW_OPERAND.into(),
    }
}
