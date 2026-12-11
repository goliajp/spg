//! The connection's named statements share one namespace with SQL `PREPARE`,
//! kept by the engine: Close drops either kind, and a `DEALLOCATE` or
//! `DISCARD ALL` the engine ran drops the connection's copy of a
//! Parse-named statement too.

use std::collections::HashMap;
use std::sync::Arc;

use super::PreparedStmt;
use crate::ServerState;

/// Close (`C`) of statement `name`.
pub(super) fn close(
    state: &Arc<ServerState>,
    prepared: &mut HashMap<String, PreparedStmt>,
    name: &str,
) {
    prepared.remove(name);
    if let Ok(mut eng) = crate::handles::local(state) {
        eng.close_statement(name);
    }
}

/// After a message that can run `DEALLOCATE` or `DISCARD ALL` (a simple
/// query, an Execute),
/// forget the statements it dropped.
pub(super) fn forget_dropped(
    msg_type: u8,
    state: &Arc<ServerState>,
    prepared: &mut HashMap<String, PreparedStmt>,
) {
    if !matches!(msg_type, b'Q' | b'E') {
        return;
    }
    let Ok(mut eng) = crate::handles::local(state) else {
        return;
    };
    for name in eng.take_dropped_statements() {
        prepared.remove(&name);
    }
}
