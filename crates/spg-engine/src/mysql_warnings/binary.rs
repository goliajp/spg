use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::Statement;
use spg_sql::parser::ParseError;
use spg_storage::{ColumnSchema, Value};

use crate::{CancelToken, Engine, EngineError, MysqlRowParam, QueryResult, TxId};

pub type PreparedMetadata = Result<(Vec<u32>, Vec<ColumnSchema>, usize), EngineError>;
pub type PreparedExecution = Result<(Statement, Option<String>), EngineError>;

impl Engine {
    /// `stmt` with `values` for its parameters, as text the log reads back in
    /// a MySQL session; `None` when it cannot be written so.
    #[must_use]
    #[doc(hidden)]
    pub fn mysql_bound_sql(stmt: &Statement, values: &[Value<'static>]) -> Option<String> {
        let mut bound = stmt.clone();
        crate::substitute_placeholders(&mut bound, values).ok()?;
        Some(in_mysql_quotes(&crate::mysql_logged_text(&bound)))
    }

    pub(super) fn in_mysql_binary_tx<R>(&mut self, tx: TxId, f: impl FnOnce(&mut Self) -> R) -> R {
        let _stack = crate::stack_depth::enter();
        let saved = self.current_tx.replace(tx);
        self.install_thread_names();
        self.install_statement_names();
        let result = f(self);
        self.current_tx = saved;
        self.install_thread_names();
        self.install_statement_names();
        result
    }

    /// Parse, check and describe a MySQL binary statement in its connection's transaction.
    /// The outer error is a parse failure, and the inner error is a prepare diagnostic.
    ///
    /// # Errors
    /// Returns parse and prepare failures before the caller registers a handle.
    pub fn prepare_mysql_binary(
        &mut self,
        sql: &str,
        tx: TxId,
    ) -> Result<PreparedMetadata, ParseError> {
        self.in_mysql_binary_tx(tx, |engine| {
            engine.set_mysql_prepare_warnings(Vec::new());
            let stmt = engine.prepare(sql)?;
            Ok((|| {
                engine.check_mysql_prepare(&stmt)?;
                let (params, mut columns) = engine.describe_prepared(&stmt);
                engine.mysql_columns(&mut columns, sql);
                let count = engine.mysql_prepare_diagnostics(&stmt);
                Ok((params, columns, count))
            })())
        })
    }

    /// Reparse and settle a MySQL binary statement in its connection's transaction.
    /// Returns the execution tree and the optional statement text for the WAL.
    ///
    /// # Errors
    /// Preserves parse failures and returns recursive analysis failures as engine errors.
    pub fn prepare_mysql_binary_execute(
        &mut self,
        tx: TxId,
        sql: &str,
        row_params: &[MysqlRowParam<'_>],
        values: &[Value<'static>],
    ) -> Result<PreparedExecution, ParseError> {
        self.in_mysql_binary_tx(tx, |engine| {
            let mut stmt = engine.prepare_mysql_execute(sql, row_params)?;
            let settled = match engine.mysql_settle_prepared_conditions(&mut stmt) {
                Ok(settled) => settled,
                Err(error) => return Ok(Err(error)),
            };
            let bound = || Self::mysql_bound_sql(&stmt, values);
            let render = match stmt {
                Statement::Select(_) if !values.is_empty() => None,
                Statement::Insert(_) | Statement::Update(_) | Statement::Delete(_)
                    if settled || !values.is_empty() =>
                {
                    bound()
                }
                _ if values.is_empty() => Some(sql.to_string()),
                _ => bound(),
            };
            Ok(Ok((stmt, render)))
        })
    }

    /// Execute a MySQL binary statement after its declaration diagnostics have been sent.
    ///
    /// # Errors
    /// Returns an error if binding or executing the statement fails.
    pub fn execute_mysql_binary(
        &mut self,
        stmt: Statement,
        params: &[Value<'static>],
        tx: TxId,
        sql: &str,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        self.in_mysql_binary_tx(tx, |engine| {
            let reported = matches!(&stmt, Statement::CreateTable(_) | Statement::AlterTable(_));
            let before = core::mem::replace(&mut engine.sess_mut().mysql_binary_execute, reported);
            let result = engine.execute_prepared_in_as(stmt, params, tx, cancel, Some(sql));
            engine.sess_mut().mysql_binary_execute = before;
            result
        })
    }

    pub(super) fn prepare_mysql_condition_reads(
        &mut self,
        stmt: &Statement,
    ) -> Result<(), EngineError> {
        if !crate::mysql_number_reads::hex_marks::candidate(stmt) {
            return Ok(());
        }
        let explained = match stmt {
            Statement::Explain(e) => &e.inner,
            _ => stmt,
        };
        let strict = self.relax_for_ignore(explained);
        let _division = crate::mysql_div_zero::enter_for(self, explained);
        let _truncation = crate::mysql_truncation::enter_for(self, explained);
        let result = match self.acl_require_written_usage(stmt) {
            Ok(()) => self.mysql_read_conditions(&mut stmt.clone()).map(|_| ()),
            Err(e) => {
                let wants = crate::mysql_denial::Wants::of(self, explained);
                Err(self.finish_mysql_condition_error(e, wants.as_ref()))
            }
        };
        self.restore_after_ignore(strict);
        self.set_mysql_prepare_warnings(crate::mysql_truncation::take_warned());
        result
    }
}

/// `text`, which the printer wrote for PostgreSQL, as a MySQL session's
/// record is read back: a name stands in backticks, since `"…"` may be a
/// string, and a backslash in a string is doubled, since it escapes there
/// whatever the session's `sql_mode` said.
fn in_mysql_quotes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut quote = None;
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, '\'' | '"') => {
                quote = Some(c);
                out.push(if c == '"' { '`' } else { c });
            }
            (Some(q), _) if c == q => {
                let doubled = chars.next_if_eq(&q).is_some();
                match (q, doubled) {
                    ('"', true) => out.push('"'),
                    ('"', false) => out.push('`'),
                    (_, true) => out.push_str("''"),
                    (_, false) => out.push('\''),
                }
                if !doubled {
                    quote = None;
                }
            }
            (Some('"'), '`') => out.push_str("``"),
            (Some('\''), '\\') => out.push_str("\\\\"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests;
