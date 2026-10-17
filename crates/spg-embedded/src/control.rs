//! What an embedded database tells the engine about its process, for
//! `pg_postmaster_start_time()` and `pg_control_*`: when it first opened a
//! database, and when its last checkpoint was taken. It has no cluster
//! identity, and reports no WAL position (`pg_current_wal_lsn()` is 0/0).

use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

static STARTED_AT_US: OnceLock<i64> = OnceLock::new();

/// The last checkpoint any database of this process took: when, and
/// `Engine::control_counters` then.
static CHECKPOINT: Mutex<Option<(i64, (u32, u64))>> = Mutex::new(None);

fn now_us() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX))
}

pub(crate) fn note_checkpoint(counters: (u32, u64)) {
    if let Ok(mut c) = CHECKPOINT.lock() {
        *c = Some((now_us(), counters));
    }
}

pub(crate) fn facts() -> spg_engine::ControlFacts {
    let started = *STARTED_AT_US.get_or_init(now_us);
    let (at, (next_oid, next_xid)) = CHECKPOINT
        .lock()
        .ok()
        .and_then(|c| *c)
        .unwrap_or((started, (0, 0)));
    spg_engine::ControlFacts {
        system_identifier: 0,
        checkpoint_lsn: 0,
        checkpoint_time_us: at,
        started_at_us: started,
        next_oid,
        next_xid,
    }
}
