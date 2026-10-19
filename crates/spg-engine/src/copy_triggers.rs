//! A COPY's statement triggers: `COPY t STATEMENT TRIGGERS BEFORE | AFTER`
//! around its rows, its INSERT triggers once for all of them, in the log
//! and on replay as when it ran.

use alloc::string::String;

use spg_sql::ast::Statement;

use crate::{CancelToken, Engine, EngineError};

impl Engine {
    /// `COPY table STATEMENT TRIGGERS BEFORE | AFTER`: around a COPY's rows,
    /// its INSERT statement triggers, once; between the two the session's
    /// INSERTs into the table fire none.
    pub(crate) fn copy_statement_triggers(
        &mut self,
        table: &str,
        before: bool,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        let Some(key) = self
            .active_catalog()
            .get(table)
            .map(|t| t.schema().name.clone())
        else {
            return Err(EngineError::Storage(
                spg_storage::StorageError::TableNotFound { name: table.into() },
            ));
        };
        if before {
            self.fire_statement_triggers(&key, &["INSERT"], "BEFORE", cancel)?;
            self.begin_transitions(&key);
            self.sess_mut().copy_hold = Some(key);
            return Ok(());
        }
        if self.sess().copy_hold.as_deref() == Some(key.as_str()) {
            self.sess_mut().copy_hold = None;
            let collecting = self.collects(&key);
            self.finish_transitions(&key, &["INSERT"], collecting, cancel)?;
        }
        Ok(())
    }

    /// A transaction ending with a COPY's triggers still held: COMMIT
    /// fires its AFTER ones first, ROLLBACK drops them.
    pub(crate) fn end_copy_hold(&mut self, commit: bool) -> Result<(), EngineError> {
        let Some(key) = self.sess_mut().copy_hold.take() else {
            return Ok(());
        };
        let collecting = self.collects(&key);
        if commit {
            self.finish_transitions(&key, &["INSERT"], collecting, CancelToken::none())?;
        } else if collecting {
            self.end_transitions();
        }
        Ok(())
    }

    /// `COPY table STATEMENT TRIGGERS …`, which only a transaction block may
    /// run: the transaction's end is what bounds what it holds.
    pub(crate) fn exec_copy_statement_triggers(
        &mut self,
        table: &str,
        before: bool,
        cancel: CancelToken<'_>,
    ) -> Result<crate::QueryResult, EngineError> {
        if !self.current_tx.is_some_and(|tx| self.is_tx_open(tx)) {
            return Err(EngineError::Unsupported(String::from(
                "COPY STATEMENT TRIGGERS can only be used in transaction blocks",
            )));
        }
        // only for a table one may insert into, as COPY FROM requires
        self.acl_require_write_columns(table, &[], spg_storage::priv_bits::INSERT)?;
        self.copy_statement_triggers(table, before, cancel)?;
        Ok(crate::QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    /// Around an embedded COPY's rows, the statements a server logs a COPY
    /// with, run as one would run them; none outside a transaction.
    pub(crate) fn copy_trigger_statement(
        &mut self,
        table: &str,
        table_qualified: bool,
        before: bool,
    ) -> Result<(), EngineError> {
        if !self.is_tx_open(crate::IMPLICIT_TX) {
            return Ok(());
        }
        let stmt = Statement::CopyStatementTriggers {
            table: String::from(table),
            table_qualified,
            before,
        };
        self.execute(&alloc::format!("{stmt}")).map(drop)
    }
}
