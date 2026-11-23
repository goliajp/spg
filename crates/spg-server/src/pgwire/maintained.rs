//! An ANALYZE or VACUUM of a list that failed part way, outside a
//! transaction block: what came before the failure is kept.

use std::collections::HashMap;
use std::sync::Arc;

use spg_engine::{CancelToken, EngineError, QueryResult};

use super::{Role, ci_contains, execute_and_log, settle};
use crate::{ConnState, ServerState};

/// After `sql` answered `result`: run and log, as a statement of its own,
/// what PostgreSQL had committed by then.
pub(super) fn keep_done(
    state: &Arc<ServerState>,
    sql: &str,
    result: &Result<QueryResult, EngineError>,
    role: Role,
    cancel: CancelToken<'_>,
    tx_state: u8,
    conn_state: &ConnState,
    settings: &HashMap<String, String>,
) {
    if result.is_ok() || tx_state != b'I' || !ci_contains(sql.as_bytes(), b"analyze") {
        return;
    }
    let Ok(stmt) = spg_sql::parser::parse_statement(sql) else {
        return;
    };
    let done = crate::handles::read(state)
        .ok()
        .and_then(|mut e| e.seeing_tx(conn_state.tx_id, |e| e.maintained_before_failure(&stmt)));
    if let Some(done) = done {
        let (r, logged) = execute_and_log(
            state, &done, &done, role, cancel, false, conn_state, settings,
        );
        if let Err(e) = settle(state, r, logged) {
            eprintln!("spg-server: {done}: {e}");
        }
    }
}
