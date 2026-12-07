//! What SHOW WARNINGS lists of a MySQL session's last statement.

use alloc::string::String;

use alloc::vec::Vec;
use spg_sql::ast::{AlterTableTarget, ModifyColumn, Statement};
use spg_storage::Value;

use crate::{CancelToken, Engine, EngineError, QueryResult, TxId};

impl Engine {
    pub(crate) fn mysql_note(&mut self, code: u16, message: String) {
        self.sess_mut()
            .mysql_stmt_warnings
            .push(crate::MysqlWarning {
                level: "Note",
                code,
                message,
            });
    }

    /// Replace the diagnostics area with numeric declaration warnings from binary prepare.
    pub fn mysql_prepare_diagnostics(&mut self, stmt: &Statement) -> usize {
        let mut warnings = Vec::new();
        match stmt {
            Statement::CreateTable(create) => {
                for column in &create.columns {
                    crate::mysql_decl::number_warnings(column, &mut warnings);
                }
            }
            Statement::AlterTable(alter) => {
                for target in &alter.targets {
                    if let AlterTableTarget::AddColumn { column, .. }
                    | AlterTableTarget::ModifyColumn(ModifyColumn {
                        definition: column, ..
                    }) = target
                    {
                        crate::mysql_decl::number_warnings(column, &mut warnings);
                    }
                }
            }
            _ => {}
        }
        let count = warnings.len();
        self.sess_mut().mysql_warnings = warnings;
        count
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
    ) -> Result<QueryResult, EngineError> {
        let reported = matches!(&stmt, Statement::CreateTable(_) | Statement::AlterTable(_));
        let before = core::mem::replace(&mut self.sess_mut().mysql_binary_execute, reported);
        let result = self.execute_prepared_in_as(stmt, params, tx, CancelToken::none(), Some(sql));
        self.sess_mut().mysql_binary_execute = before;
        result
    }

    /// Opens the transaction a statement with autocommit off begins by itself;
    /// `SHOW WARNINGS` is one, and still lists the statement's before it.
    /// Whether it was opened.
    pub fn begin_implicitly(&mut self, tx: TxId) -> bool {
        let warnings = core::mem::take(&mut self.sess_mut().mysql_warnings);
        let opened = self.execute_in("BEGIN", tx).is_ok();
        self.sess_mut().mysql_warnings = warnings;
        opened
    }
}
