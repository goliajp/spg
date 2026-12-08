//! A RETURNING list that calls a function whose body writes: PostgreSQL
//! 18.6 runs the call for each row the statement returns, after writing
//! it. The statement runs returning its target's columns, the calls then
//! run row by row, and the list is read from a VALUES table of those rows.
//! A `*` in the list keeps the old refusal.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, SelectItem, SelectStatement, Statement};

use super::per_row::Rows;
use crate::{CancelToken, Engine, EngineError, QueryResult};

/// The target table (whether written with its schema), its alias and the
/// RETURNING list of a DML statement.
type Target<'s> = (String, bool, String, &'s mut Vec<SelectItem>);

fn returning_of(stmt: &mut Statement) -> Option<Target<'_>> {
    let alias = |a: &Option<String>, t: &str| {
        a.clone()
            .unwrap_or_else(|| String::from(spg_sql::namespace::bare_of(t)))
    };
    match stmt {
        Statement::Insert(i) => {
            let a = alias(&i.alias, &i.table);
            Some((i.table.clone(), i.table_qualified, a, i.returning.as_mut()?))
        }
        Statement::Update(u) => {
            let a = alias(&u.alias, &u.table);
            Some((u.table.clone(), u.table_qualified, a, u.returning.as_mut()?))
        }
        Statement::Delete(d) => {
            let a = alias(&d.alias, &d.table);
            Some((d.table.clone(), d.table_qualified, a, d.returning.as_mut()?))
        }
        _ => None,
    }
}

impl Engine {
    /// A DML statement whose RETURNING calls a function that writes, run
    /// with those calls made row by row; `None` for any other statement.
    pub(crate) fn writing_returning(
        &mut self,
        stmt: &Statement,
    ) -> Result<Option<QueryResult>, EngineError> {
        let returning = match stmt {
            Statement::Insert(i) => i.returning.as_ref(),
            Statement::Update(u) => u.returning.as_ref(),
            Statement::Delete(d) => d.returning.as_ref(),
            _ => None,
        };
        let exprs = returning.into_iter().flatten().filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        });
        if self.active_catalog().functions().is_empty() && !self.calls_large_objects(exprs) {
            return Ok(None);
        }
        let mut run = stmt.clone();
        let Some((table, qualified, alias, list)) = returning_of(&mut run) else {
            return Ok(None);
        };
        let plain = list.iter().all(|i| matches!(i, SelectItem::Expr { .. }));
        let mut calls: Vec<Expr> = Vec::new();
        let mut items = list.clone();
        for item in &mut items {
            let SelectItem::Expr { expr, alias: name } = item else {
                continue;
            };
            let before = calls.len();
            let named = spg_sql::ast::figure_column_name(expr);
            crate::expr_analysis::rewrite_nodes_mut(expr, &mut |n| {
                if !self.is_writing_call(n) {
                    return false;
                }
                let at = Expr::Column(ColumnName::bare(alloc::format!("__w{}", calls.len())));
                calls.push(core::mem::replace(n, at));
                true
            });
            if calls.len() > before && name.is_none() {
                *name = named;
            }
        }
        if calls.is_empty() || !plain {
            return Ok(None);
        }
        // an updatable view is written by its own columns
        let names: Vec<String> = match self.active_catalog().get_written(&table, qualified) {
            Some(t) => t.schema().columns.iter().map(|c| c.name.clone()).collect(),
            None => self.view_column_names(&table),
        };
        if names.is_empty() {
            return Ok(None);
        }
        *list = names
            .iter()
            .map(|n| SelectItem::Expr {
                expr: Expr::Column(ColumnName::bare(n.clone())),
                alias: None,
            })
            .collect();
        let QueryResult::Rows { rows, .. } =
            self.execute_stmt_with_cancel(run, CancelToken::none())?
        else {
            return Ok(None);
        };
        let mut select = SelectStatement {
            items,
            ..SelectStatement::default()
        };
        let sql = if rows.is_empty() {
            // no row, so no call: the list reads NULL over none of the table's
            for item in &mut select.items {
                if let SelectItem::Expr { expr, .. } = item {
                    crate::expr_analysis::rewrite_nodes_mut(expr, &mut |n| {
                        let call = matches!(n, Expr::Column(c) if c.name.starts_with("__w"));
                        if call {
                            *n = Expr::Literal(spg_sql::ast::Literal::Null);
                        }
                        call
                    });
                }
            }
            let written = spg_sql::namespace::written_sql(&table, qualified);
            alloc::format!("SELECT * FROM {written} AS \"{alias}\" WHERE false")
        } else {
            let run = Rows {
                alias: &alias,
                names: &names,
                outer: &names,
                calls: &calls,
                filter: None,
            };
            let table = self.call_rows(&run, &rows)?;
            let header: Vec<String> = names
                .iter()
                .map(|n| alloc::format!("\"{}\"", n.replace('"', "\"\"")))
                .chain((0..calls.len()).map(|i| alloc::format!("__w{i}")))
                .collect();
            alloc::format!(
                "SELECT * FROM (VALUES {}) AS \"{alias}\"({})",
                table.join(", "),
                header.join(", ")
            )
        };
        let Statement::Select(from) =
            spg_sql::parser::parse_stored_statement(&sql).map_err(EngineError::Parse)?
        else {
            return Ok(None);
        };
        select.from = from.from;
        select.where_ = from.where_;
        self.exec_select_cancel(&select, CancelToken::none())
            .map(Some)
    }
}
