//! A `COPY … FROM … FREEZE` PostgreSQL refuses is refused once the copy
//! has begun and before any row is stored, as there.

use std::sync::Arc;

use spg_engine::EngineError;

use crate::ServerState;

/// The engine's refusal of this COPY's FREEZE, if it has one; inside a
/// transaction block it leaves the block aborted.
pub(super) fn refusal(
    state: &Arc<ServerState>,
    conn_state: &crate::ConnState,
    (options, table, qualified): (&spg_sql::ast::CopyOptions, &str, bool),
    tx_state: &mut u8,
) -> std::io::Result<Option<EngineError>> {
    if !options.freeze {
        return Ok(None);
    }
    let refused = crate::handles::write(state)
        .map_err(|_| std::io::Error::other("engine rwlock poisoned"))?
        .check_copy_freeze(conn_state.tx_id, table, qualified);
    let Err(e) = refused else {
        return Ok(None);
    };
    if *tx_state == b'T' {
        *tx_state = b'E';
    }
    Ok(Some(e))
}
