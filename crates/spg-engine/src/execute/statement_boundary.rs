use spg_sql::ast::Statement;

use crate::{CancelToken, Engine, EngineError, QueryResult};

impl Engine {
    /// 9.2.0 (S1/S2) — a statement a host asked the engine to run, as opposed to one a trigger, a
    /// function or a cursor runs inside it: what it leaves for the host's log is set here, once.
    pub(super) fn execute_top_level(
        &mut self,
        mut stmt: Statement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        self.committed_row_changes = None;
        self.statement_undo = None;
        let hosts = self.epq_statement_starts();
        self.pending_implicit_dependencies = None;
        // An autocommit statement's writer version is its own: the extended protocol's entry kept
        // the last statement's, so every autocommit statement a connection sent that way wrote
        // under one version — and a failed one aborted it under rows already committed.
        self.release_statement_fk_claims();
        self.stmt_writer_version = None;
        self.rel_lock_waiting
            .store(false, core::sync::atomic::Ordering::Relaxed);
        debug_assert!(
            self.prepared_commit.is_none(),
            "a prepared COMMIT was never finished"
        );
        let outer_commit_may_split = self.commit_may_split;
        self.commit_may_split |= core::mem::take(&mut self.split_commit_requested);
        let as_rows =
            core::mem::take(&mut self.row_redo_requested) && self.autocommit_logs_rows(&mut stmt);
        crate::stmt_sequences::clear();
        crate::stmt_large_objects::clear();
        crate::stmt_ranges::set_statement(self.active_catalog());
        let outermost = self.begin_notice_pass();
        let result = self
            .check_mysql_temporal_declarations(&stmt)
            .and_then(|()| self.execute_stmt_with_cancel(stmt, cancel));
        self.end_statement_locals(result.is_err());
        self.take_back_large_objects(result.is_err());
        self.stmt_table_wants.lock().clear();
        self.finish_draws();
        // what a first run matched, its wait note and what it holds meanwhile
        // last only while it waits to run again; asked here, where the
        // statement ends, not where a trigger's statement inside it does
        let waits = matches!(result, Err(EngineError::LockWouldBlock));
        // a wait that failed its block is run again only to say so
        self.end_notice_pass(outermost, waits && !self.current_tx_aborted());
        if !waits {
            if hosts {
                self.clear_epq();
            }
            self.end_waiting_statement();
        }
        self.commit_may_split = outer_commit_may_split;
        if as_rows {
            self.capture_autocommit_rows(result.is_ok());
        }
        result
    }
}
