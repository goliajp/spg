//! A statement that fails inside a transaction block ends the block at
//! once, as PostgreSQL aborts it: its work is taken back and its locks
//! released before the client is answered, instead of at the ROLLBACK it
//! may send much later. The block stays aborted on the wire until then.

use crate::ServerState;

/// Before this connection is next answered ready: end its block if a
/// statement failed it, logging the ROLLBACK under the same section,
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
    let local = crate::handles::local(state);
    if !local.is_ok_and(|e| e.ends_on_failure(tx) || e.failed_subtransaction(tx).is_some()) {
        return Ok(());
    }
    if let Some(name) = crate::handles::local(state)
        .ok()
        .and_then(|e| e.failed_subtransaction(tx))
    {
        return end_subtransaction(state, conn_state, native, &name);
    }
    // next to readers first, as a client's ROLLBACK: the engine sends it
    // to the tables it takes rows back from, or alone
    let mut section = crate::handles::Section::Read;
    let (mut engine, r) = loop {
        let Ok(mut engine) = section.enter(state) else {
            return Ok(());
        };
        if !engine.ends_on_failure(tx) {
            return Ok(());
        }
        let r = engine.end_failed_block(tx);
        match crate::handles::Section::retry(&r) {
            Some(next) => section = next,
            None => break (engine, r),
        }
    };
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

/// [`end_if_aborted`] for a statement that failed inside savepoint `name`:
/// what came after it goes, and its locks, as PostgreSQL aborts the
/// subtransaction; the block's own stay.
fn end_subtransaction(
    state: &ServerState,
    conn_state: &crate::ConnState,
    native: bool,
    name: &str,
) -> std::io::Result<()> {
    let tx = conn_state.tx_id;
    let Ok(mut engine) = crate::handles::write(state) else {
        return Ok(());
    };
    if engine.failed_subtransaction(tx).as_deref() != Some(name) {
        return Ok(());
    }
    let r = engine.end_failed_subtransaction(tx, name);
    let sql = format!("ROLLBACK TO SAVEPOINT {}", spg_sql::keywords::quote(name));
    if native {
        return match r {
            Ok(_) => {
                crate::wal_session::log_native_statement(state, &engine, conn_state, &sql, false)
            }
            Err(_) => Ok(()),
        };
    }
    super::log_wire_statement(state, &mut engine, &sql, &r, conn_state).map(drop)
}
