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
use crate::{
    BackendPidFn, BackendRoleFn, BackendSignalFn, ControlFn, DiskBytesFn, HbaFn, PgConfigFn,
    ServerSettingFn, TzAbbrevMeaningFn, TzZoneAbbrevsFn, WalLsnFn,
};

struct Hooks {
    backend_pid: Option<BackendPidFn>,
    backend_signal: Option<BackendSignalFn>,
    backend_role: Option<BackendRoleFn>,
    wal_lsn: Option<WalLsnFn>,
    disk_bytes: Option<DiskBytesFn>,
    control: Option<ControlFn>,
    hba: Option<HbaFn>,
    pg_config: Option<PgConfigFn>,
    tz_abbrevs: Option<(TzAbbrevMeaningFn, TzZoneAbbrevsFn)>,
    tz_localize: Option<crate::TzLocalizeFn>,
    server_setting: Option<ServerSettingFn>,
    cancel_requested: Option<fn() -> bool>,
    client_query: Option<fn() -> alloc::string::String>,
}

static HOOKS: Lock<Hooks> = Lock::new(Hooks {
    backend_pid: None,
    backend_signal: None,
    backend_role: None,
    wal_lsn: None,
    disk_bytes: None,
    control: None,
    hba: None,
    pg_config: None,
    tz_abbrevs: None,
    tz_localize: None,
    server_setting: None,
    cancel_requested: None,
    client_query: None,
});

pub(crate) fn set_backend_pid(f: BackendPidFn) {
    HOOKS.lock().backend_pid = Some(f);
}

pub(crate) fn set_backend_signal(f: BackendSignalFn) {
    HOOKS.lock().backend_signal = Some(f);
}

pub(crate) fn set_backend_role(f: BackendRoleFn) {
    HOOKS.lock().backend_role = Some(f);
}

/// The role connection `pid` logged in as; `None` when no live connection
/// carries that id, or with no host.
pub(crate) fn backend_role(pid: u32) -> Option<alloc::string::String> {
    let f = HOOKS.lock().backend_role;
    f.and_then(|f| f(pid))
}

pub(crate) fn set_cancel_requested(f: fn() -> bool) {
    HOOKS.lock().cancel_requested = Some(f);
}

/// Whether the calling connection has been asked to cancel its statement
/// (a CancelRequest, `pg_cancel_backend`, MySQL's `KILL QUERY`).
pub(crate) fn cancel_requested() -> bool {
    let f = HOOKS.lock().cancel_requested;
    f.is_some_and(|f| f())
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

pub(crate) fn set_client_query(f: fn() -> alloc::string::String) {
    HOOKS.lock().client_query = Some(f);
}

/// The whole message the calling connection's client sent for what runs
/// now (`current_query()`); empty with no host.
pub(crate) fn client_query() -> alloc::string::String {
    let f = HOOKS.lock().client_query;
    f.map(|f| f()).unwrap_or_default()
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

pub(crate) fn set_tz_abbrevs(meaning: TzAbbrevMeaningFn, zone_abbrevs: TzZoneAbbrevsFn) {
    HOOKS.lock().tz_abbrevs = Some((meaning, zone_abbrevs));
}

/// What `abbr` meant in `zone` at `utc_micros` (see `TzAbbrevMeaningFn`);
/// `None` with no host tzdb.
pub(crate) fn tz_abbrev_meaning(
    zone: &str,
    abbr: &str,
    utc_micros: i64,
    fallback: bool,
) -> Option<(i64, bool)> {
    let f = HOOKS.lock().tz_abbrevs;
    f.and_then(|(meaning, _)| meaning(zone, abbr, utc_micros, fallback))
}

/// The designations `zone` has used; none with no host tzdb.
pub(crate) fn tz_zone_abbrevs(zone: &str) -> alloc::vec::Vec<alloc::string::String> {
    let f = HOOKS.lock().tz_abbrevs;
    f.map_or_else(alloc::vec::Vec::new, |(_, list)| list(zone))
}

pub(crate) fn set_tz_localize(f: crate::TzLocalizeFn) {
    HOOKS.lock().tz_localize = Some(f);
}

/// The host's named-zone reading of a wall clock, for a path that has no
/// evaluation context (an INSERT's literals).
pub(crate) fn tz_localize() -> Option<crate::TzLocalizeFn> {
    HOOKS.lock().tz_localize
}

pub(crate) fn set_server_setting(f: ServerSettingFn) {
    HOOKS.lock().server_setting = Some(f);
}

/// The host's own value of the setting `name` and its `pg_settings.source`;
/// `None` with no host, or for one it leaves at the default.
pub(crate) fn server_setting(name: &str) -> Option<(alloc::string::String, &'static str)> {
    let f = HOOKS.lock().server_setting;
    f.and_then(|f| f(name))
}

/// A session starts in the server's zone, as a PostgreSQL session starts in
/// the one postgresql.conf names, and RESET returns it there; Etc/UTC is the
/// UTC a session without a zone already reads in.
pub(crate) fn seed_server_zone(bag: &mut crate::SessionBag) {
    let zone = crate::host::server_setting("timezone").map(|s| s.0);
    if let Some(zone) = zone.filter(|z| z != "Etc/UTC") {
        bag.session_params.entry("timezone".into()).or_insert(zone);
    }
}
