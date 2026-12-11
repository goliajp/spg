//! A Parse message's statement, read through the plan cache, and the check
//! Bind makes again when the search path decided what its names reach.

use std::borrow::Cow;

use spg_engine::{EngineError, TxId};

use super::bind_error::BindError;
use super::statement_position::{ExecuteError, in_parse_text};
use super::{
    Portal, PreparedStmt, deferred_parse, encode_row_description_body, engine_error_to_wire,
    in_session,
};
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

/// `portal`, its statement read again when the search path reads its type
/// names otherwise than at Parse, as PostgreSQL 18.6 analyzes a cached
/// statement again after `search_path` changes. The parameter types stay
/// as Parse fixed them; a statement whose result would change is refused
/// as PostgreSQL refuses it.
pub(super) fn reread_by_path(
    portal: (String, Portal),
    prepared: &mut std::collections::HashMap<String, PreparedStmt>,
    state: &std::sync::Arc<ServerState>,
    tx_id: TxId,
) -> Result<(String, Portal), BindError> {
    let Some(stmt) = prepared.get_mut(&portal.1.stmt_name) else {
        return Ok(portal);
    };
    let raised = |(sqlstate, message): (Cow<'static, str>, String)| {
        BindError::Value(EngineError::Raised { sqlstate, message })
    };
    let poisoned = || raised((Cow::Borrowed("XX000"), "Bind: engine lock poisoned".into()));
    // nothing any session did since can have moved the path: no engine is asked
    let Some(touched) = stmt.reading.touched() else {
        return Ok(portal);
    };
    // read in a read section: a write one would hold every other session up at each Bind
    let now = crate::handles::read(state)
        .map_err(|_| poisoned())?
        .seeing_tx(tx_id, |e| e.type_reading_moved(&stmt.reading));
    let Some(now) = now else {
        stmt.reading.unmoved_since(touched);
        return Ok(portal);
    };
    if !stmt.reading.reads_otherwise(&now) {
        stmt.reading.keep_under(&now);
        return Ok(portal);
    }
    let mut eng = crate::handles::write(state).map_err(|_| poisoned())?;
    let (ast, deferred, names_by_path) =
        parse_cached(&mut eng, (&stmt.sql, &stmt.text), &mut None).map_err(raised)?;
    let (_, columns) = eng
        .seeing_tx(tx_id, |e| {
            e.describe_prepared_declared(&ast, &stmt.param_type_oids)
        })
        .map_err(BindError::Value)?;
    let body = (!columns.is_empty()).then(|| encode_row_description_body(&columns, &[], &[]));
    if body != stmt.row_desc_body {
        let message = String::from("cached plan must not change result type");
        return Err(raised((Cow::Borrowed("0A000"), message)));
    }
    stmt.zone_sites = eng.seeing_tx(tx_id, |e| e.binds_zone_sites(&ast, &stmt.bind_oids));
    stmt.reads_clock = spg_engine::statement_reads_the_clock(&ast, false);
    (stmt.ast, stmt.deferred, stmt.names_by_path) = (ast, deferred, names_by_path);
    stmt.reading = now;
    Ok(portal)
}
