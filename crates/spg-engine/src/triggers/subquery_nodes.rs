//! A subquery inside a PL/pgSQL expression runs when the expression is
//! evaluated, so it sees what the body wrote before it.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement, Statement};
use spg_storage::{ColumnSchema, Row, Value};

use super::{
    SelectIntoResolver, substitute_locals, substitute_new_old,
    substitute_trigger_context_in_select, value_to_literal_expr,
};
use crate::eval::EvalError;

/// Replace `node`, when it is a subquery or a test against one (`EXISTS`,
/// `IN`, a row comparison), with the value it has now.
pub(super) fn resolve(
    node: &mut Expr,
    (new_row, old_row): (Option<&Row<'static>>, Option<&Row<'static>>),
    locals: &BTreeMap<String, Value>,
    columns: &[ColumnSchema],
    resolver: &SelectIntoResolver<'_>,
) -> Result<(), EvalError> {
    let (sub, outer): (&mut SelectStatement, Vec<&mut Expr>) = match node {
        Expr::ScalarSubquery(s) | Expr::Exists { subquery: s, .. } => (s, Vec::new()),
        Expr::InSubquery { expr, subquery, .. } => (subquery, alloc::vec![&mut **expr]),
        Expr::RowInSubquery { row, subquery, .. } | Expr::RowCmpSubquery { row, subquery, .. } => {
            (subquery, row.iter_mut().collect())
        }
        _ => return Ok(()),
    };
    substitute_trigger_context_in_select(sub, new_row, old_row, locals, columns)?;
    for e in outer {
        substitute_locals(e, locals);
        substitute_new_old(e, new_row, old_row, columns)?;
    }
    let select = match &*node {
        Expr::ScalarSubquery(s) => (**s).clone(),
        test => SelectStatement {
            items: alloc::vec![SelectItem::Expr {
                expr: test.clone(),
                alias: None,
            }],
            ..SelectStatement::default()
        },
    };
    let v =
        resolver(&Statement::Select(select)).map_err(crate::plpgsql::errors::into_eval_error)?;
    *node = value_to_literal_expr(&[], 0, v);
    Ok(())
}
