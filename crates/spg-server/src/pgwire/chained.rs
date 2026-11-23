//! `COMMIT AND CHAIN` / `ROLLBACK AND CHAIN`: the end of the transaction
//! and the BEGIN of the next are two statements of the log, as PostgreSQL
//! runs them one after the other.

use std::collections::HashMap;
use std::sync::Arc;

use spg_engine::{CancelToken, EngineError, QueryResult};
use spg_sql::ast::{Statement, TransactionModes};
use spg_sql::tx_control::{TxControl, tx_control};

use super::{Logged, Role, execute_and_log, settle};
use crate::ServerState;

/// Is `sql` an `AND CHAIN`, and of a COMMIT?
pub(crate) fn commits(sql: &str) -> Option<bool> {
    match tx_control(sql)? {
        TxControl::Commit { chain: true } => Some(true),
        TxControl::Rollback { chain: true } => Some(false),
        _ => None,
    }
}

/// The statement that ends the transaction, and the one that begins the
/// next.
pub(crate) fn halves(commit: bool, modes: TransactionModes) -> (&'static str, String) {
    let end = if commit { "COMMIT" } else { "ROLLBACK" };
    (end, Statement::Begin(modes).to_string())
}

pub(super) fn execute(
    state: &Arc<ServerState>,
    commit: bool,
    role: Role,
    cancel: CancelToken<'_>,
    conn_in_tx: bool,
    conn_state: &crate::ConnState,
    settings: &HashMap<String, String>,
) -> (Result<QueryResult, EngineError>, std::io::Result<Logged>) {
    let modes = crate::handles::local(state)
        .map_err(|_| EngineError::Unsupported("engine rwlock poisoned".into()))
        .and_then(|mut e| e.seeing_tx(conn_state.tx_id, |e| e.chained_modes(commit)));
    let (end, begin) = match modes {
        Ok(modes) => halves(commit, modes),
        Err(e) => return (Err(e), Ok(Logged::default())),
    };
    let mut run = |sql: &str, in_tx| {
        let (r, logged) =
            execute_and_log(state, sql, sql, role, cancel, in_tx, conn_state, settings);
        settle(state, r, logged)
    };
    let done = run(end, conn_in_tx).and_then(|done| run(&begin, false).map(|_| done));
    (done, Ok(Logged::default()))
}
