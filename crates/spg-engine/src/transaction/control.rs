//! Transaction control outside the block it needs, and `AND CHAIN`.

use alloc::borrow::Cow;
use alloc::format;
use alloc::string::String;

use spg_sql::ast::{Statement, TransactionModes};

use crate::{CancelToken, Engine, EngineError, QueryResult, TxId};

fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    }
}

impl Engine {
    /// Commands that need their own transaction also reject an implicit script block.
    pub(crate) fn require_no_transaction_block(&self, command: &str) -> Result<(), EngineError> {
        let reason = if self.own_open_tx().is_some() {
            "cannot run inside a transaction block"
        } else if self.sess().routine_depth > 0 {
            "cannot be executed from a function"
        } else {
            return Ok(());
        };
        Err(EngineError::Unsupported(format!("{command} {reason}")))
    }

    /// The transaction block `command` runs in; refused outside one, the
    /// block a host opened around a script included.
    pub(crate) fn block_for(&self, command: &str) -> Result<TxId, EngineError> {
        self.own_open_tx()
            .filter(|tx| !self.tx_is_implicit(*tx))
            .ok_or_else(|| {
                raised(
                    "25P01",
                    format!("{command} can only be used in transaction blocks"),
                )
            })
    }

    /// A COMMIT or ROLLBACK in a script with no block of its own ends the
    /// one the host opened around it, and PostgreSQL says so.
    pub(crate) fn end_block(&mut self, commit: bool) -> Result<QueryResult, EngineError> {
        if self.own_open_tx().is_some_and(|tx| self.tx_is_implicit(tx)) {
            self.warning("there is no transaction in progress".into());
        }
        self.end_copy_hold(commit)?;
        if commit {
            self.exec_commit()
        } else {
            self.exec_rollback()
        }
    }

    pub(crate) fn prepare_transaction_disabled(&mut self) -> Result<QueryResult, EngineError> {
        if self.in_mysql_dialect() || self.sess().routine_depth > 0 {
            return Err(EngineError::Unsupported(String::from(
                "prepared transactions are disabled HINT: Set \"max_prepared_transactions\" \
                 to a nonzero value.",
            )));
        }
        if self.own_open_tx().is_none_or(|tx| self.tx_is_implicit(tx)) {
            self.warning(String::from("there is no transaction in progress"));
            return Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: false,
            });
        }
        self.rollback_fits_here()?;
        self.end_block(false)?;
        Err(raised(
            "55000",
            String::from(
                "prepared transactions are disabled\nHINT:  Set \"max_prepared_transactions\" to a nonzero value.",
            ),
        ))
    }

    pub(crate) fn finish_prepared_transaction(
        &self,
        command: &str,
        gid: &str,
    ) -> Result<QueryResult, EngineError> {
        self.require_no_transaction_block(command)?;
        Err(raised(
            "42704",
            format!("prepared transaction with identifier \"{gid}\" does not exist"),
        ))
    }

    /// The transaction block a savepoint command about `name` runs in.
    /// `None` when there is nothing to do: MySQL takes a SAVEPOINT outside
    /// a transaction, and forgets it at once.
    pub(super) fn savepoint_block(
        &self,
        command: &str,
        name: &str,
    ) -> Result<Option<TxId>, EngineError> {
        if !self.in_mysql_dialect() {
            return self.block_for(command).map(Some);
        }
        match self.own_open_tx() {
            None if command != "SAVEPOINT" => Err(self.no_savepoint(name)),
            tx => Ok(tx),
        }
    }

    pub(super) fn no_savepoint(&self, name: &str) -> EngineError {
        if self.in_mysql_dialect() {
            return raised("42000", format!("SAVEPOINT {name} does not exist"));
        }
        raised("3B001", format!("savepoint \"{name}\" does not exist"))
    }

    /// The modes the transaction `AND CHAIN` begins takes over.
    ///
    /// # Errors
    /// Outside a transaction block, as PostgreSQL; MySQL begins one there.
    pub fn chained_modes(&self, commit: bool) -> Result<TransactionModes, EngineError> {
        if self.in_mysql_dialect() && self.own_open_tx().is_none() {
            return Ok(TransactionModes::default());
        }
        let command = if commit {
            "COMMIT AND CHAIN"
        } else {
            "ROLLBACK AND CHAIN"
        };
        self.block_for(command)?;
        let s = self.sess();
        Ok(TransactionModes {
            isolation: Some(s.current_isolation_level),
            read_only: Some(s.current_tx_read_only),
            deferrable: Some(s.current_tx_deferrable),
        })
    }

    /// `COMMIT AND CHAIN` / `ROLLBACK AND CHAIN`, for a host that runs it
    /// as one statement.
    pub(crate) fn end_and_chain(
        &mut self,
        commit: bool,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let modes = self.chained_modes(commit)?;
        let end = if commit {
            Statement::Commit
        } else {
            Statement::Rollback
        };
        let done = self.execute_stmt_unsurfaced(end, cancel)?;
        let ran_as_rollback = self.ran_as_rollback;
        self.execute_stmt_unsurfaced(Statement::Begin(modes), cancel)?;
        self.ran_as_rollback = ran_as_rollback;
        Ok(done)
    }

    /// A statement of the block `tx`, if one is open, failed before the
    /// engine ran it: it did not parse, or its values did not. PostgreSQL
    /// aborts the block; MySQL fails the statement alone.
    pub fn fail_transaction(&mut self, tx: TxId) {
        if !self.in_mysql_dialect()
            && let Some(st) = self.tx_catalogs.get_mut(&tx)
        {
            st.aborted = true;
        }
    }

    /// Whether `tx` is a block a statement failed in that PostgreSQL has
    /// already ended: aborted, with no savepoint to return to, and not
    /// MySQL's, where a failed statement leaves the transaction open.
    #[must_use]
    pub fn ends_on_failure(&self, tx: TxId) -> bool {
        !self.in_mysql_dialect()
            && self.tx_catalogs.get(&tx).is_some_and(|st| {
                st.aborted
                    && !st.ended_early
                    && st.savepoints.is_empty()
                    && st.place_savepoints.is_empty()
            })
    }

    /// End the failed block `tx` at once, as PostgreSQL aborts it when the
    /// statement fails: its work taken back and its locks released, so no
    /// other connection waits for the client's ROLLBACK. An empty aborted
    /// block stands for it until then, refusing every statement but its
    /// end. The host runs this where a ROLLBACK runs, and logs the ROLLBACK.
    ///
    /// # Errors
    /// The ROLLBACK's or the new block's, which leaves it as it was.
    pub fn end_failed_block(&mut self, tx: TxId) -> Result<QueryResult, EngineError> {
        let done = self.execute_in("ROLLBACK", tx)?;
        self.execute_in("BEGIN", tx)?;
        if let Some(st) = self.tx_catalogs.get_mut(&tx) {
            st.aborted = true;
            st.ended_early = true;
        }
        Ok(done)
    }

    /// The innermost savepoint of `tx`, when a statement failed inside it
    /// and PostgreSQL has already taken back what came after it: aborted,
    /// and not MySQL's. (Taking it back again is a no-op.)
    #[must_use]
    pub fn failed_subtransaction(&self, tx: TxId) -> Option<String> {
        if self.in_mysql_dialect() {
            return None;
        }
        let st = self.tx_catalogs.get(&tx)?;
        if !st.aborted || st.ended_early {
            return None;
        }
        (st.place_savepoints.last().map(|(n, _)| n))
            .or_else(|| st.savepoints.last().map(|(n, ..)| n))
            .cloned()
    }

    /// Take back what came after savepoint `name` of the failed block `tx`
    /// at once, its locks with it, as PostgreSQL aborts the subtransaction
    /// a statement fails in; the block stays aborted until the client's
    /// ROLLBACK TO or ROLLBACK. The host runs this in a write section and
    /// logs the ROLLBACK TO.
    ///
    /// # Errors
    /// The ROLLBACK TO's, which leaves the block as it was.
    pub fn end_failed_subtransaction(
        &mut self,
        tx: TxId,
        name: &str,
    ) -> Result<QueryResult, EngineError> {
        let sql = format!("ROLLBACK TO SAVEPOINT {}", spg_sql::keywords::quote(name));
        let done = self.execute_in(&sql, tx)?;
        if let Some(st) = self.tx_catalogs.get_mut(&tx) {
            st.aborted = true;
        }
        Ok(done)
    }
}
