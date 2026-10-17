//! What the server tells the engine about its cluster, for `pg_control_*`
//! and `pg_postmaster_start_time()`: the cluster id the replication
//! handshake already uses, where the WAL file starts (the last checkpoint's
//! redo point, kept in its header), when the snapshot that checkpoint wrote
//! was written, and when this process started.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

struct Cluster {
    id: u64,
    snapshot: Option<PathBuf>,
    started_at_us: i64,
}

static CLUSTER: OnceLock<Cluster> = OnceLock::new();

/// `Engine::control_counters` as the snapshot file was last written.
static COUNTERS: Mutex<(u32, u64)> = Mutex::new((0, 0));

/// The engine's counters as a snapshot of it is written to the database
/// file: a checkpoint, recovery's end, or a statement without a WAL.
pub(crate) fn note_checkpoint(counters: (u32, u64)) {
    if let Ok(mut c) = COUNTERS.lock() {
        *c = counters;
    }
}

fn micros(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX))
}

/// Records the cluster's identity and snapshot file, as the server starts.
pub(crate) fn init(id: u64, snapshot: Option<PathBuf>) {
    let _ = CLUSTER.set(Cluster {
        id,
        snapshot,
        started_at_us: micros(SystemTime::now()),
    });
}

pub(crate) fn facts() -> spg_engine::ControlFacts {
    let Some(c) = CLUSTER.get() else {
        return spg_engine::ControlFacts::default();
    };
    let written = c
        .snapshot
        .as_deref()
        .and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| m.modified().ok())
        .map_or(c.started_at_us, micros);
    let (next_oid, next_xid) = COUNTERS.lock().map_or((0, 0), |c| *c);
    spg_engine::ControlFacts {
        system_identifier: c.id,
        checkpoint_lsn: crate::wal_file::WAL_ORIGIN_LSN.load(std::sync::atomic::Ordering::Acquire),
        checkpoint_time_us: written,
        started_at_us: c.started_at_us,
        next_oid,
        next_xid,
    }
}

/// What `pg_config()` reports from here: where this binary is.
pub(crate) fn pg_config() -> Vec<(String, String)> {
    let bin = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.display().to_string()));
    bin.map(|d| (String::from("BINDIR"), d))
        .into_iter()
        .collect()
}
