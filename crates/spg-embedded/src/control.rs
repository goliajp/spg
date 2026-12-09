//! What an embedded database tells the engine about its process, for
//! `pg_postmaster_start_time()` and `pg_control_*`: when it first opened a
//! database. It has no cluster identity, and reports no WAL position
//! (`pg_current_wal_lsn()` is 0/0). Each database records its own last
//! checkpoint in the engine (`Engine::note_checkpoint`), as each
//! PostgreSQL data directory has its own control file.

use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

static STARTED_AT_US: OnceLock<i64> = OnceLock::new();

pub(crate) fn now_us() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX))
}

pub(crate) fn facts() -> spg_engine::ControlFacts {
    let started = *STARTED_AT_US.get_or_init(now_us);
    spg_engine::ControlFacts {
        system_identifier: 0,
        checkpoint_lsn: 0,
        checkpoint_time_us: started,
        started_at_us: started,
        next_oid: 0,
        next_xid: 0,
    }
}
