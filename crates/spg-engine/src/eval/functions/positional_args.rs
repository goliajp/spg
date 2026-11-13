//! A SQL function's `$n` inside the subqueries of its body: the engine runs
//! those apart from the call's context, so each goes in as the value.

use spg_sql::ast::{Expr, SelectItem, SelectStatement, Statement};
use spg_storage::Value;

use crate::eval::EvalError;

/// `e` with each `$n` it holds, its subqueries' included, as the call's value.
pub(super) fn bound(e: Expr, values: &[Value<'static>]) -> Result<Expr, EvalError> {
    let mut stmt = Statement::Select(SelectStatement {
        items: alloc::vec![SelectItem::Expr {
            expr: e,
            alias: None,
        }],
        ..Default::default()
    });
    crate::substitute::substitute_arguments(&mut stmt, values, &[])
        .map_err(crate::plpgsql::errors::engine_to_eval)?;
    match stmt {
        Statement::Select(s) => match s.items.into_iter().next() {
            Some(SelectItem::Expr { expr, .. }) => Ok(expr),
            _ => unreachable!("the one item put in"),
        },
        _ => unreachable!("a SELECT put in"),
    }
}
