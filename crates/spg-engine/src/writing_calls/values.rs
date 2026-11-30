//! An INSERT's VALUES cells that call a user function: run before the
//! rows are read, which happens with no engine to run a body with.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem};
use spg_storage::Value;

use super::value_expr;
use crate::{CancelToken, Engine, EngineError};

impl Engine {
    /// An INSERT's VALUES cells that call a user function, as their values:
    /// they are read later with no engine to run a body with.
    pub(crate) fn pre_resolve_values_calls(
        &mut self,
        rows: &mut [Vec<Expr>],
    ) -> Result<(), EngineError> {
        // and MySQL's SLEEP, which books its sleep with the engine the row loop has not got
        let mysql = self.sess().speaks_mysql;
        let functions = !self.active_catalog().functions().is_empty();
        if !functions && !mysql {
            return Ok(());
        }
        for cell in rows.iter_mut().flatten() {
            let mut calls = false;
            crate::expr_analysis::rewrite_nodes_mut(cell, &mut |n| {
                let sleep = |name: &str| mysql && name.eq_ignore_ascii_case("sleep");
                let user = |name: &str| {
                    functions && !self.active_catalog().functions_on_path(name).is_empty()
                };
                calls |= matches!(n, Expr::FunctionCall { name, .. } if sleep(name) || user(name));
                false
            });
            if !calls {
                continue;
            }
            self.resolve_writing_calls_in(cell, &[])?;
            let probe = spg_sql::ast::SelectStatement {
                items: alloc::vec![SelectItem::Expr {
                    expr: cell.clone(),
                    alias: None
                }],
                ..spg_sql::ast::SelectStatement::default()
            };
            if let crate::QueryResult::Rows { rows, .. } =
                self.exec_select_cancel(&probe, CancelToken::none())?
            {
                let v = rows
                    .into_iter()
                    .next()
                    .and_then(|r| r.values.into_iter().next());
                *cell = value_expr(v.unwrap_or(Value::Null))?;
            }
        }
        Ok(())
    }
}
