//! The COMMIT a MySQL statement begins with: DDL, START TRANSACTION, LOCK
//! TABLES or `SET autocommit = 1` in an open transaction ends it first. It is
//! logged as the COMMIT it is, ahead of the statement; the log had the
//! statement alone, and recovery rolled back what it had committed.

use spg_engine::{EngineError, QueryResult};

use super::{Logged, log_row_redo_commit, log_statement};

/// Logs it, if the last statement began with one.
pub(super) fn log(
    state: &crate::ServerState,
    engine: &mut spg_engine::Engine,
    conn_state: &crate::ConnState,
) -> std::io::Result<Logged> {
    match engine.take_implicit_commit() {
        None => Ok(Logged::default()),
        Some(rows) if !rows.is_empty() => log_row_redo_commit(state, engine, conn_state, &rows),
        Some(_) => {
            let done: Result<QueryResult, EngineError> = Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: true,
            });
            // the statement may have opened the next transaction by now
            let ended = (false, crate::TxEdge::Closes, true, true);
            log_statement(state, engine, "COMMIT", &done, conn_state, ended)
        }
    }
}

/// [`log`] for a statement that now waits for a lock and runs again.
pub(crate) fn log_now(
    state: &crate::ServerState,
    engine: &mut spg_engine::Engine,
    conn_state: &crate::ConnState,
) -> std::io::Result<Logged> {
    if let Some(end) = log(state, engine, conn_state)?.flush_to {
        crate::wal::wal_flush_to(state, end)?;
    }
    Ok(Logged::default())
}
