//! A statement that fails inside a transaction block ends the block at
//! once, as PostgreSQL aborts it: its work is taken back and its locks
//! released before the client is answered, instead of at the ROLLBACK it
//! may send much later. The block stays aborted on the wire until then.

use crate::ServerState;

/// Before this connection is next answered ready: end its block if a
/// statement failed it, logging the ROLLBACK under the same write section,
/// before any other connection can write what the block held; `native`
/// for the native protocol, which logs its statements its own way. A
/// block the server opened around a script is the script's to end.
pub(crate) fn end_if_aborted(
    state: &ServerState,
    conn_state: &crate::ConnState,
    native: bool,
) -> std::io::Result<()> {
    let tx = conn_state.tx_id;
    // the connection's own slot answers without a section
    if !crate::handles::local(state).is_ok_and(|e| e.ends_on_failure(tx)) {
        return Ok(());
    }
    let Ok(mut engine) = crate::handles::write(state) else {
        return Ok(());
    };
    if !engine.ends_on_failure(tx) {
        return Ok(());
    }
    let r = engine.end_failed_block(tx);
    if native {
        return match r {
            Ok(_) => crate::wal_session::log_native_statement(
                state, &engine, conn_state, "ROLLBACK", false,
            ),
            Err(_) => Ok(()),
        };
    }
    super::log_wire_statement(state, &mut engine, "ROLLBACK", &r, conn_state).map(drop)
}
