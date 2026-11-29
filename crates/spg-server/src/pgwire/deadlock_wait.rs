//! A deadlock is reported once the transaction it aborts has waited
//! `deadlock_timeout`, as PostgreSQL 18.6 reports it: its detector runs
//! in the waiter whose timer runs out, the first to wait, and until then
//! that waiter holds its locks and the other side waits on. The report
//! names the cycle in its DETAIL and sends the client to the log.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use spg_engine::{CancelToken, EngineError, QueryResult};

/// `deadlock_timeout`, one second unless the session set it.
fn timeout(settings: &HashMap<String, String>) -> Duration {
    let ms = (settings.get("deadlock_timeout"))
        .and_then(|raw| super::parse_timeout_ms(raw))
        .unwrap_or(1000);
    Duration::from_millis(ms)
}

/// For a statement that began to wait at `since` and lost a deadlock:
/// wait out the rest of `deadlock_timeout`, unless it is cancelled first.
pub(super) fn hold(
    since: Instant,
    settings: &HashMap<String, String>,
    cancel: CancelToken<'_>,
) -> Result<(), EngineError> {
    let left = (since + timeout(settings)).saturating_duration_since(Instant::now());
    super::sleep_for(u64::try_from(left.as_micros()).unwrap_or(u64::MAX), cancel)
}

/// A lost deadlock with its DETAIL and HINT, as PostgreSQL words them.
pub(super) fn reported(
    state: &crate::ServerState,
    result: Result<QueryResult, EngineError>,
) -> Result<QueryResult, EngineError> {
    let Err(EngineError::LockDeadlock) = result else {
        return result;
    };
    let detail = crate::handles::local(state)
        .ok()
        .and_then(|e| e.take_deadlock_detail());
    // the row it waited for, when it was one, comes after the HINT
    let (detail, context) = match detail.as_deref().map(|d| d.split_once("\nCONTEXT:  ")) {
        Some(Some((d, c))) => (Some(d.to_string()), format!("\nCONTEXT:  {c}")),
        _ => (detail, String::new()),
    };
    let detail = detail.map_or_else(String::new, |d| format!("DETAIL:  {d}\n"));
    Err(EngineError::Hinted {
        hint: format!("{detail}HINT:  See server log for query details.{context}"),
        inner: Box::new(EngineError::LockDeadlock),
    })
}
