//! A COPY's statement triggers: `COPY t STATEMENT TRIGGERS BEFORE | AFTER`
//! around its rows, its INSERT triggers once for all of them, in the log
//! and on replay as when it ran.
//!
//! The relation a COPY names is bound once, when the COPY starts: each
//! record runs an INSERT that names the table again, so a BEFORE row
//! trigger that moved the search path (`set_config('search_path',
//! 'nowhere', true)`) left the next record with `relation "d" does not
//! exist`. PostgreSQL 18.6 binds the name once and fills that relation
//! to the last record.

use alloc::string::String;

use spg_sql::ast::Statement;
use spg_sql::namespace::is_qualified;
use spg_storage::Catalog;

use crate::{CancelToken, Engine, EngineError};

impl Engine {
    /// `table` as the key the search path takes it to now, written with
    /// its schema. A written schema, a MySQL name, a temporary table (its
    /// key is bare and is not the name) and a name the path does not reach
    /// are kept.
    pub(crate) fn bound_copy_target(
        &self,
        cat: &Catalog,
        table: &str,
        qualified: bool,
    ) -> (String, bool) {
        if self.sess().speaks_mysql || qualified || is_qualified(table) {
            return (String::from(table), qualified);
        }
        match cat.path_key(table) {
            Some(key) if is_qualified(&key) || key == table => (key, true),
            _ => (String::from(table), qualified),
        }
    }

    /// `COPY table STATEMENT TRIGGERS BEFORE | AFTER`: around a COPY's rows,
    /// its INSERT statement triggers, once; between the two the session's
    /// INSERTs into the table fire none.
    pub(crate) fn copy_statement_triggers(
        &mut self,
        (table, qualified): (&str, bool),
        before: bool,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        let Some(key) = self
            .active_catalog()
            .get_written(table, qualified)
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
        stmt: &Statement,
        cancel: CancelToken<'_>,
    ) -> Result<crate::QueryResult, EngineError> {
        let Statement::CopyStatementTriggers {
            table,
            table_qualified,
            before,
        } = stmt
        else {
            unreachable!("only a COPY STATEMENT TRIGGERS statement is dispatched here")
        };
        let (table, before) = ((table.as_str(), *table_qualified), *before);
        if !self.current_tx.is_some_and(|tx| self.is_tx_open(tx)) {
            return Err(EngineError::Unsupported(String::from(
                "COPY STATEMENT TRIGGERS can only be used in transaction blocks",
            )));
        }
        // only for a table one may insert into, as COPY FROM requires; the
        // AFTER one releases only what a BEFORE one checked and held, and
        // the search path a trigger moved since would check another table
        if before {
            // the table the triggers resolve, not the bare name along the path
            let key = self.target_key(table.0, table.1);
            let key = crate::bind_names::exact_name(self.active_catalog(), &key);
            self.acl_require_write_columns(&key, &[], spg_storage::priv_bits::INSERT)?;
        }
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
