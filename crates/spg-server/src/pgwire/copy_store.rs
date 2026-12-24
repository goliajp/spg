//! Storing one row of a COPY FROM, and which failures `ON_ERROR set_null`
//! does not put down to the row.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use spg_engine::EngineError;
use spg_engine::copy_from::CopyRowErrors;

use super::{CopyInFailure, copy_in_execute};
use crate::{ConnState, ServerState};

/// Whether a row failed on a lock another transaction holds, or a deadlock
/// over one, also inside a trigger: nothing is wrong with the row itself.
fn had_to_wait(e: &EngineError) -> bool {
    matches!(e, EngineError::LockWouldBlock) || super::engine_error_to_wire(e).0 == "40P01"
}

/// Run one row's INSERT. A row that fails is dropped under SPG's `ON_ERROR
/// set_null`, unless what failed is the wait for another transaction.
pub(super) fn copy_in_store(
    state: &Arc<ServerState>,
    conn_state: &ConnState,
    errors: &CopyRowErrors,
    sql: &str,
    inserted: &mut u64,
) -> Result<(), CopyInFailure> {
    // no fsync: the COMMIT, or the end of a COPY that has none, covers it
    match copy_in_execute(state, conn_state, sql, false) {
        Ok(wrote) => {
            conn_state.tx_wrote.store(true, Ordering::Relaxed);
            *inserted += wrote;
            Ok(())
        }
        Err(CopyInFailure::Engine(e)) if errors.drops_any_failure() && !had_to_wait(&e) => Ok(()),
        Err(e) => Err(e),
    }
}
