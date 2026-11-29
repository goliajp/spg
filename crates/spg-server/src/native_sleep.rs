//! The `pg_sleep` a native-protocol statement asked for, served by the
//! host after the engine lock is released, as the PostgreSQL wire does.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use spg_engine::{EngineError, QueryResult};

/// `result` once the sleep it asked for is served; a cancel or timeout
/// during it is the statement's answer.
pub(crate) fn slept(
    micros: u64,
    cancel: &Arc<AtomicBool>,
    result: Result<QueryResult, EngineError>,
) -> Result<QueryResult, EngineError> {
    let token = spg_engine::CancelToken::from_flag(cancel);
    match crate::pgwire::serve_pg_sleep(micros, token) {
        Err(e) => Err(e),
        Ok(()) => result,
    }
}
