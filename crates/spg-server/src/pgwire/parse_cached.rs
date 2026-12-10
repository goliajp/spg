//! A Parse message's statement, read through the plan cache, and the check
//! Bind makes again when the search path decided what its names reach.

use std::borrow::Cow;

use spg_engine::{EngineError, TxId};

use super::bind_error::BindError;
use super::statement_position::{ExecuteError, in_parse_text};
use super::{PreparedStmt, deferred_parse, engine_error_to_wire, in_session};
use crate::ServerState;

/// `sql` parsed once for Bind and Execute to reuse, a refusal PostgreSQL
/// raises at Execute instead, and whether the search path read two of its
/// FROM names apart. A parse error fails Parse, at its place in `text`.
pub(super) fn parse_cached(
    eng: &mut spg_engine::Engine,
    (sql, text): (&str, &str),
    error_position: &mut Option<usize>,
) -> Result<(spg_sql::ast::Statement, Option<ExecuteError>, bool), (Cow<'static, str>, String)> {
    // the parser's own sentence with no stage label, in the class a simple Query gives it
    match eng.prepare_cached_by_path(sql) {
        Ok((ast, by_path)) => Ok((ast, None, by_path)),
        Err(e) => {
            let message = format!("{e}");
            let e = EngineError::Parse(e);
            let at = in_parse_text(&e, text, sql);
            let refusal = (engine_error_to_wire(&e).0, message);
            if !deferred_parse::defers(sql, &refusal.1) {
                *error_position = at;
                return Err(refusal);
            }
            let deferred = Some((refusal.0, refusal.1, at));
            Ok((spg_sql::ast::Statement::Empty, deferred, false))
        }
    }
}

/// A statement whose FROM names the search path read apart at Parse,
/// checked again under the path at Bind.
pub(super) fn recheck_names(
    stmt: &PreparedStmt,
    session: &mut Option<crate::handles::EngineUse>,
    state: &ServerState,
    tx_id: TxId,
) -> Result<(), BindError> {
    if !stmt.names_by_path {
        return Ok(());
    }
    let e = in_session(session, state)?;
    e.seeing_tx(tx_id, |e| e.refuse_duplicate_names_in(&stmt.sql))
        .map_err(|p| BindError::Value(EngineError::Parse(p)))
}
