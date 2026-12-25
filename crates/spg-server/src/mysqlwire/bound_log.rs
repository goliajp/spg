//! The record of a prepared statement the binary protocol executed.

use spg_engine::{Engine, EngineError, QueryResult};
use spg_sql::ast::Statement;
use spg_storage::Value;

use crate::pgwire::{Logged, implicit_commit, log_bound_statement, log_wire_statement};
use crate::{ConnState, ServerState};

/// Log what the statement `sql` did, under the guard it ran under; see
/// `log_wire_statement`. `render` is its text with the values written in.
/// Without one, `stmt` is either a SELECT, rendered here if the log keeps
/// it, or a write that cannot be rendered, which is an error.
pub(super) fn log_executed(
    (state, engine, conn_state): (&ServerState, &mut Engine, &ConnState),
    (sql, render, stmt): (&str, Option<String>, Option<Statement>),
    values: &[Value<'static>],
    result: &Result<QueryResult, EngineError>,
) -> std::io::Result<Logged> {
    let unrendered =
        || std::io::Error::other("the statement could not be rendered for the write-ahead log");
    if matches!(result, Err(EngineError::LockWouldBlock)) {
        return implicit_commit::log_now(state, engine, conn_state);
    }
    if let Some(text) = render {
        return log_wire_statement(state, engine, &text, result, conn_state);
    }
    let select = stmt.ok_or_else(unrendered)?;
    if !matches!(select, Statement::Select(_)) {
        return Err(unrendered());
    }
    let bound = || Engine::mysql_bound_sql(&select, values).ok_or_else(unrendered);
    log_bound_statement(state, engine, sql, bound, result, conn_state)
}
