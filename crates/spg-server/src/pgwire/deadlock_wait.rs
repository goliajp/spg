//! A deadlock is reported once the transaction it aborts has waited
//! `deadlock_timeout`, as PostgreSQL 18.6 reports it: its detector runs
//! in the waiter whose timer runs out, the first to wait, and until then
//! that waiter holds its locks and the other side waits on.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use spg_engine::{CancelToken, EngineError};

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
