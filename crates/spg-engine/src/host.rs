//! 9.2.0 — what the host process tells the engine about itself: the
//! connection the calling thread serves, how to signal another one, and
//! where its log stands.
//!
//! These are the same for every handle and every expression, so they are
//! kept once for the process. They rode on each evaluation context, and a
//! context built without them answered `pg_backend_pid()` with 1: in a
//! WHERE, a join's ON, EXISTS, an aggregate's FILTER or an ORDER BY —
//! where PostgreSQL 18 answers the caller's pid in all of them — so a
//! monitor's `WHERE pid <> pg_backend_pid()` kept its own rows.

use crate::sync::Lock;
use crate::{BackendPidFn, BackendSignalFn, ControlFn, DiskBytesFn, HbaFn, PgConfigFn, WalLsnFn};

struct Hooks {
    backend_pid: Option<BackendPidFn>,
    backend_signal: Option<BackendSignalFn>,
    wal_lsn: Option<WalLsnFn>,
    disk_bytes: Option<DiskBytesFn>,
    control: Option<ControlFn>,
    hba: Option<HbaFn>,
    pg_config: Option<PgConfigFn>,
}

static HOOKS: Lock<Hooks> = Lock::new(Hooks {
    backend_pid: None,
    backend_signal: None,
    wal_lsn: None,
    disk_bytes: None,
    control: None,
    hba: None,
    pg_config: None,
});

pub(crate) fn set_backend_pid(f: BackendPidFn) {
    HOOKS.lock().backend_pid = Some(f);
}

pub(crate) fn set_backend_signal(f: BackendSignalFn) {
    HOOKS.lock().backend_signal = Some(f);
}

pub(crate) fn set_wal_lsn(f: WalLsnFn) {
    HOOKS.lock().wal_lsn = Some(f);
}

pub(crate) fn set_disk_bytes(f: DiskBytesFn) {
    HOOKS.lock().disk_bytes = Some(f);
}

/// The bytes the database occupies on disk; `None` with no host files.
pub(crate) fn disk_bytes() -> Option<u64> {
    let f = HOOKS.lock().disk_bytes;
    f.map(|f| f())
}

/// The calling connection's id; 1 with no host (one logical connection).
pub(crate) fn backend_pid() -> u32 {
    let f = HOOKS.lock().backend_pid;
    f.map_or(1, |f| f())
}

/// Ask the host to cancel (or end) connection `pid`; false with no host,
/// which has nothing to signal.
pub(crate) fn signal_backend(pid: u32, terminate: bool) -> bool {
    let f = HOOKS.lock().backend_signal;
    f.is_some_and(|f| f(pid, terminate))
}

/// Where the log stands; 0 with no host.
pub(crate) fn wal_lsn() -> u64 {
    let f = HOOKS.lock().wal_lsn;
    f.map_or(0, |f| f())
}

/// What a host keeps about its cluster, for `pg_control_*` and the time the
/// server started.
#[derive(Debug, Clone, Copy, Default)]
pub struct ControlFacts {
    /// The cluster's identity, fixed when its storage was created.
    pub system_identifier: u64,
    /// The last checkpoint's redo point.
    pub checkpoint_lsn: u64,
    /// When the last checkpoint was written, in microseconds since the Unix
    /// epoch.
    pub checkpoint_time_us: i64,
    /// When the server started, in microseconds since the Unix epoch.
    pub started_at_us: i64,
    /// `Engine::control_counters` as the last checkpoint was written; 0
    /// when the host has not recorded them, and the live ones answer.
    pub next_oid: u32,
    pub next_xid: u64,
}

pub(crate) fn set_control(f: ControlFn) {
    HOOKS.lock().control = Some(f);
}

/// The host's cluster facts; `None` with no host.
pub(crate) fn control() -> Option<ControlFacts> {
    let f = HOOKS.lock().control;
    f.map(|f| f())
}

pub(crate) fn set_hba(f: HbaFn) {
    HOOKS.lock().hba = Some(f);
}

/// The host's authentication file; `None` with no host.
pub(crate) fn hba() -> Option<crate::HbaFile> {
    let f = HOOKS.lock().hba;
    f.map(|f| f())
}

pub(crate) fn set_pg_config(f: PgConfigFn) {
    HOOKS.lock().pg_config = Some(f);
}

/// What the host reports for `pg_config()`, by name; `None` with no host.
pub(crate) fn pg_config() -> Option<alloc::vec::Vec<(alloc::string::String, alloc::string::String)>>
{
    let f = HOOKS.lock().pg_config;
    f.map(|f| f())
}
