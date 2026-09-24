//! SPG daemon — TCP listener that accepts wire frames and dispatches them.
//!
//! v0.10 CLI:
//!
//! ```text
//! spg-server [addr] [db_path] [audit_path] [wal_path]
//! ```
//!
//! - `addr` defaults to `127.0.0.1:5544`.
//! - `db_path` (2nd positional) is the catalog snapshot file. With WAL off it
//!   is rewritten atomically after every successful DDL / DML. With WAL on
//!   it's only the *initial* checkpoint — runtime writes go to the WAL.
//! - `audit_path` enables an append-only BLAKE3 hash-chain audit log — every
//!   successful DDL / DML is bound to the previous entry by hash, so any
//!   tamper / reorder / splice is caught on startup.
//! - `wal_path` enables a write-ahead log: every successful `CommandOk` SQL
//!   text is appended (length-prefixed, fsync'd). On startup the WAL is
//!   replayed on top of the db snapshot; an open transaction at end-of-WAL
//!   (e.g. server crash mid-COMMIT) is auto-rolled-back.
//!
//! Pass `-` (or omit) to skip any positional after the first.

mod alloc_budget;
mod autovacuum;
mod backup;
mod flusher;
mod freezer;
mod manifest;
mod observability;
mod prefetch;
mod pubsub;
mod tempstore;

thread_local! {
    /// v6.7.6 — single-cell handoff for the prefetch hit count.
    /// `load_manifest_and_preload_cold` runs before
    /// `Arc<ServerState>` is constructed, so it stashes the count
    /// here and `main()` drains it into `state.metrics
    /// .cold_prefetch_hits` after the state is built.
    static PREFETCH_HITS_BOOT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
mod commands;
mod hba;
mod logical;
mod mysqlwire;
mod pgwire;
mod replication;
mod scram;
mod wal;
mod wal_file;
mod wal_session;
mod wire;

use std::collections::{BTreeMap, VecDeque};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use spg_audit::AuditLog;
use spg_engine::{Engine, EngineError, QueryResult, Role};
use spg_storage::{ColumnSchema, DataType, Row, Value};
use spg_wire::{
    Frame, FrameError, Op, build_error_response, build_stats_response, decode, parse_auth,
    parse_auth_user, parse_query,
};

pub(crate) use commands::*;
pub(crate) use wal::*;
use wire::{emit_result, write_frame};

/// v5.5.1: custom global allocator that enforces the per-query memory budget
/// (`SPG_MAX_QUERY_BYTES`). See the `alloc_budget` module for the model.
#[global_allocator]
static GLOBAL_ALLOC: alloc_budget::BudgetAllocator = alloc_budget::BudgetAllocator;

/// v5.5.1: default `SPG_MAX_QUERY_BYTES` when the env is unset — 256 MiB.
/// A runaway-query safety net that is on by default; set `SPG_MAX_QUERY_BYTES=0`
/// to disable (unlimited).
const DEFAULT_MAX_QUERY_BYTES: u64 = 256 * 1024 * 1024;

const DEFAULT_ADDR: &str = "127.0.0.1:5544";
const READ_CHUNK: usize = 4096;
/// Rows per `DataRowBatch` frame (v3.3.0). Caps in-memory frame size
/// on huge SELECTs while still amortising the per-frame header.
const BATCH_ROWS_PER_FRAME: usize = 256;
/// v4.33: cadence at which the accept loop polls the shutdown flag
/// and the drain loop polls `active_connections`. 50 ms keeps SIGTERM
/// → process-exit latency under ~100 ms when no in-flight work
/// remains, without burning a measurable CPU slice when idle.
const SHUTDOWN_POLL: Duration = Duration::from_millis(50);
/// v4.33: default `SPG_SHUTDOWN_DEADLINE_SEC`. Mirrors systemd's
/// `DefaultTimeoutStopSec` so operators don't surprise the supervisor.
const DEFAULT_SHUTDOWN_DEADLINE_SEC: u64 = 30;
/// v4.42: cap on tasks the commit-barrier leader pulls into one
/// group before fsyncing. A single group is one batched
/// `write_all` + one `sync_data` regardless of group size, so the
/// bigger the group the better the fsync amortisation — but the
/// per-group prepare (sequential `execute_in(sql, t)` under the
/// engine write lock) is linear in group size, so an unbounded
/// group would let a single bursty client starve readers behind
/// `engine.write()`. 16 is the same heuristic PG's `commit_delay`
/// uses as a sensible upper bound for default workloads; can be
/// raised via `SPG_COMMIT_GROUP_MAX` for benchmark experiments
/// where prepare-time is small (single-row INSERTs).
const DEFAULT_COMMIT_GROUP_MAX: usize = 16;

/// v4.33 graceful shutdown — flipped by the SIGTERM/SIGINT handler.
/// The main accept loop polls this between non-blocking accepts so it
/// can break out, then waits for active connections to drain (bounded
/// by `SPG_SHUTDOWN_DEADLINE_SEC`) before returning. Async-signal-safe:
/// the handler only does an atomic store.
static SHUTDOWN_FLAG: AtomicBool = AtomicBool::new(false);

/// v4.2 + v4.5 resource limits. Each field is `None` = unlimited.
#[derive(Debug, Default, Clone, Copy)]
struct Limits {
    /// Maximum concurrent client connections. New accepts beyond
    /// this number get a clear error and the socket closes
    /// immediately. None = unlimited.
    max_connections: Option<usize>,
    /// Maximum rows a single SELECT may return. Enforced inside the
    /// engine so a runaway full-scan can't blow the server's heap
    /// before the result is shaped into wire frames.
    max_query_rows: Option<usize>,
    /// v5.5.1: per-query memory ceiling in bytes, enforced at the global
    /// allocator (see `alloc_budget`). `None` = use `DEFAULT_MAX_QUERY_BYTES`
    /// (256 MiB, on by default); explicit `0` via `SPG_MAX_QUERY_BYTES=0` =
    /// unlimited. A query whose live allocation crosses the ceiling trips its
    /// cancel flag and bails with `EngineError::Cancelled`.
    max_query_bytes: Option<u64>,
    /// v4.5: per-query wall-clock budget (milliseconds). When set, a
    /// watchdog thread starts on each `Query` frame, flips a
    /// `CancelToken` after the budget, and shuts down the TCP stream
    /// so a stuck server thread can't hold the connection open
    /// past the budget either.
    query_timeout_ms: Option<u64>,
    /// v6.10.1 — `SPG_MAX_QUERY_NS` per-query CPU/wall budget in
    /// nanoseconds. Finer-grained than `query_timeout_ms` (1ms
    /// resolution): a 250µs query budget surfaces as 250000 ns
    /// here, whereas `_MS` rounds to 1 ms. When both envs are
    /// set, the *tighter* effective deadline wins. Defaults to
    /// `None` (no budget, same as the legacy path).
    max_query_ns: Option<u64>,
    /// v4.5: close a connection that has been idle (no incoming
    /// frame) for this many seconds. Implemented via the OS
    /// read timeout on the TCP socket — when `read()` returns
    /// `WouldBlock` the handle loop exits cleanly.
    idle_timeout_sec: Option<u64>,
    /// v4.33: when set, every query whose dispatch wall-clock
    /// exceeds this threshold (milliseconds) emits one JSON line
    /// on stderr. Mirrors `SPG_LOG_FORMAT=json`'s field naming so
    /// the same log pipeline can ingest both. Defaults off.
    slow_query_log_ms: Option<u64>,
    /// v4.33: when set, the WAL appender refuses writes whose
    /// volume's free space (per `statvfs`) is below this byte
    /// count. Returns `ErrorKind::StorageFull` with a clear
    /// message; reads keep serving. Defaults off.
    wal_min_free_bytes: Option<u64>,
    /// v4.33: bound the time SIGTERM/SIGINT waits for active
    /// connections to drain before `process::exit(0)`. None means
    /// "use `DEFAULT_SHUTDOWN_DEADLINE_SEC`" — there is no
    /// "wait forever" mode (operators wanting that don't need a
    /// signal handler at all).
    shutdown_deadline_sec: Option<u64>,
}

/// v4.29 chaos: when set, the WAL appender refuses any write that
/// would push the on-disk WAL past this byte count. Returns a
/// clear ENOSPC-like error to the caller; the server stays alive
/// and previously committed state is intact. Zero cost when unset.
#[derive(Debug, Default, Clone, Copy)]
struct ChaosKnobs {
    wal_quota_bytes: Option<u64>,
    /// v7.39 (round 190, D13) — `SPG_FAIL_FSYNC_AT=K`: the K-th
    /// client-path WAL `sync_data` (1-based, counted process-wide)
    /// fails once with EIO. Exercises the fsync-failure rollback:
    /// pre-r190 the group's already-appended bytes stayed in the WAL
    /// file after the in-memory rollback, so the NEXT successful
    /// fsync made them durable and replay resurrected the rolled-
    /// back statements (silent-wrong; caught by the r190 chaos pin).
    /// Test-only.
    fail_fsync_at: Option<u64>,
    /// 9.2.0 — `SPG_CHAOS_FSYNC_DELAY_US=N`: every client-path WAL fsync
    /// takes N µs longer, as it does on a real disk. The group-commit pin
    /// needs commits to arrive while an fsync is running, which a
    /// tmpfs-backed test directory (where fsync costs nothing) never
    /// produces. Test-only.
    fsync_delay_us: Option<u64>,
    /// 9.2.0 — `SPG_CHAOS_CHECKPOINT_EXIT_AFTER=N`: a checkpoint ends the
    /// process right after its step N (1 manifest, 2 snapshot, 3 new WAL
    /// file), with nothing flushed or unwound — a crash at that point.
    /// Test-only.
    checkpoint_exit_after: Option<u64>,
    /// v4.34: when true, the dispatch-time preflight check that
    /// rejects oversize writes before any engine mutation is
    /// skipped. The append still fails inside `append_wal*`, which
    /// is exactly what exercises the implicit-BEGIN..COMMIT
    /// rollback path end-to-end (chaos test asserts no phantom
    /// row survives). Test-only — production deployments leave
    /// this false.
    disable_wal_preflight: bool,
}

/// v4.42 — outcome a `CommitTask` is acked with by the group leader.
/// `result` is the engine-level outcome from the auto-commit wrap
/// (prepare → `execute_in(sql)` → install via `execute_in("COMMIT", ...)`);
/// `wal_outcome` is the leader's batched `write_all` + `sync_data`
/// result, so each follower can keep the v4.41.1 "WAL append failed:
/// ..." error shape on the wire. On `wal_outcome` Err the leader has
/// already issued `execute_in("ROLLBACK", t)` for every survivor —
/// the dispatch thread reads `wal_outcome` only to surface the error
/// to the client.
struct CommitResult {
    result: Result<QueryResult, EngineError>,
    wal_outcome: std::io::Result<()>,
    /// r1055 (D29) — true when the leader already ran the audit
    /// barrier for this task (audit_path configured on the server).
    /// Post-hoc audit call sites must skip when set, or the entry
    /// doubles.
    audited: bool,
}

/// v4.42 — one entry in the commit-barrier queue. The dispatch thread
/// pushes `{ sql, cancel_flag, ack }` and waits on its `ack` channel;
/// the elected leader drains the queue under `engine.write()`, runs
/// each task's BEGIN+sql in its own `TxId` slot under that task's
/// `cancel_flag` (so per-query watchdog timeouts still fire even
/// when the SQL is being executed by another connection's leader
/// loop), batches the WAL bytes, fsyncs once, then installs
/// (COMMIT or ROLLBACK per `wal_outcome`) and fans out the
/// `CommitResult` to every task's `ack`.
struct CommitTask {
    sql: String,
    cancel_flag: Arc<AtomicBool>,
    ack: SyncSender<CommitResult>,
    /// v7.37.15 (r172) — effective `synchronous_commit` captured at
    /// dispatch time (session GUC, falling back to the env default).
    /// The leader fsyncs a group iff any member wants sync; an
    /// all-async group's append skips `sync_data` and the flusher
    /// bounds the loss window.
    sync_commit: bool,
    /// v7.39.2 — the statement was issued on a MySQL session.
    ///
    /// Recovery replays the SQL TEXT, so the dialect has to travel with
    /// it or every MySQL-only column marker is parsed away — measured
    /// on 7.39.1, `TINYINT` came back `smallint` after a restart.
    mysql: bool,
    /// 9.2.0 — the connection's session: the leader executes the task
    /// as that session, not as whichever one the leader's thread holds.
    session: u32,
    /// 9.2.0 — whether the record says whose statement it is (see
    /// `wal_session`); false for a caller that has no connection (the
    /// native protocol). The leader builds those records under the lock
    /// it writes under: built earlier, a checkpoint in between would
    /// leave the statement without its session's `SESSION_OPEN`.
    tagged: bool,
}

/// v4.42 — shared commit-barrier state. The mutex serialises queue
/// pushes against leader drains; `leader_active` is the latch that
/// decides whether an arriving task drives the group itself (it
/// becomes the leader) or just waits on its `ack` channel for a
/// concurrent leader to ack it. Rolling drain: the leader loops
/// until it observes `pending.is_empty()` under this mutex, then
/// flips `leader_active` back to false and exits.
struct CommitQueueState {
    pending: VecDeque<CommitTask>,
    leader_active: bool,
}

/// v7.39 (round 178) — run one auto-commit write through the commit
/// barrier: enqueue, drive the leader if this caller won the baton,
/// wait for the ack. Shared by the native-wire wrap path (v4.42) and
/// the pgwire plain-DML path (r178) so both fan into the same group
/// fsync. `sync_commit` is resolved here from the session GUC —
/// callers must NOT hold the engine lock.
/// 7.38.1 (S2.4 rider) — the lock-wait loops' pacing. A flat 5 ms nap
/// per retry taxed every conflicted statement half a commit's worth of
/// idle time; measured on pgbench tellers c4/c8 the flat nap held SPG
/// to ~350-580 tps against PG18's 1000+. Exponential from 100 µs
/// (most conflicts resolve within the holder's current statement) up
/// to a 5 ms ceiling keeps the retry cheap when the wait is short and
/// polite when it is long.
/// v7.38.2 (R2 S3.1) — always-on lock-wait retry counter, round-438
/// style: two relaxed adds on a path that is about to SLEEP cost
/// nothing, and a counter you must remember to enable is a counter
/// you do not have when you need it. `RETRIES` counts backoff sleeps
/// (= statement re-executions); `RETRY_SLEEP_US` accumulates the time
/// spent asleep, so a bench can price the poll-vs-wake gap exactly.
pub(crate) static LOCK_WAIT_RETRIES: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
pub(crate) static LOCK_WAIT_SLEEP_US: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

pub(crate) fn lock_wait_backoff(attempt: u32) {
    let us = 100u64.saturating_mul(1u64 << attempt.min(6)); // 100µs..6.4ms
    let us = us.min(5_000);
    LOCK_WAIT_RETRIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    LOCK_WAIT_SLEEP_US.fetch_add(us, std::sync::atomic::Ordering::Relaxed);
    std::thread::sleep(std::time::Duration::from_micros(us));
}

pub(crate) fn commit_queue_execute(
    state: &ServerState,
    conn: Option<&ConnState>,
    sql: String,
    cancel_flag: &Arc<AtomicBool>,
    lock_deadline: Option<std::time::Instant>,
) -> (Result<QueryResult, EngineError>, std::io::Result<()>, bool) {
    // 7.38.1 S2.2 — the whole enqueue/ack cycle sits in a retry loop:
    // an autocommit writer that hit another transaction's tuple lock
    // waits here, outside every engine guard, and re-enqueues (PG
    // waits forever at lock_timeout=0; a wait-for cycle terminates
    // via the engine's deadlock detector, which answers the victim).
    let mut waits = 0u32;
    loop {
        let (ack_tx, ack_rx) = mpsc::sync_channel::<CommitResult>(1);
        // The session the statement belongs to — the calling thread's —
        // and what it says about durability and dialect (recovery needs
        // the dialect).
        let (session, sync_commit, mysql) = match state.engine.read() {
            Ok(e) => (
                e.current_session(),
                crate::wal::engine_sync_commit(&e),
                e.in_mysql_dialect(),
            ),
            Err(_) => (0, session_sync_commit(state), false),
        };
        let task = CommitTask {
            sql: sql.clone(),
            cancel_flag: Arc::clone(cancel_flag),
            ack: ack_tx,
            sync_commit,
            mysql,
            session,
            tagged: conn.is_some(),
        };
        if std::env::var("SPG_COMMIT_TRACE").is_ok() {
            use std::sync::atomic::Ordering;
            eprintln!(
                "spg-server: commit-trace solo={} coalesced_groups={} coalesced_tasks={} window_us={}",
                crate::wal::COMMIT_GROUPS_SOLO.load(Ordering::Relaxed),
                crate::wal::COMMIT_GROUPS_COALESCED.load(Ordering::Relaxed),
                crate::wal::COMMIT_TASKS_COALESCED.load(Ordering::Relaxed),
                crate::wal::ADAPTIVE_COMMIT_WINDOW_US.load(Ordering::Relaxed),
            );
        }
        let became_leader = enqueue_commit_task(state, task);
        if became_leader {
            run_leader_commit_round(state);
        }
        match ack_rx.recv() {
            Ok(CommitResult {
                result,
                wal_outcome,
                audited,
            }) => {
                if matches!(result, Err(EngineError::LockWouldBlock)) {
                    if let Some(d) = lock_deadline
                        && std::time::Instant::now() >= d
                    {
                        return (
                            Err(EngineError::Unsupported(
                                "canceling statement due to lock timeout".into(),
                            )),
                            Ok(()),
                            false,
                        );
                    }
                    lock_wait_backoff(waits);
                    waits += 1;
                    continue;
                }
                // 9.2.0 — the leader wrote this connection's
                // SESSION_OPEN in front of the statement.
                if let Some(c) = conn
                    && wal_outcome.is_ok()
                    && crate::wal::queued_task_is_logged(&sql, &result)
                {
                    // (The leader marked the session as described in the
                    // current WAL file, under the lock it wrote under.)
                    c.wal_session_open
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                }
                return (result, wal_outcome, audited);
            }
            Err(_) => {
                return (
                    Err(EngineError::Unsupported(
                        "commit barrier: ack channel closed before result arrived".into(),
                    )),
                    Ok(()),
                    false,
                );
            }
        }
    }
}

pub(crate) struct ServerState {
    /// v7.40.11 — the settings this server was started with
    /// (`-c name=value`), applied to every session before the
    /// `ALTER DATABASE/ROLE SET` defaults and before whatever the
    /// connection itself asks for. PostgreSQL's order of specificity,
    /// lowest first.
    pub(crate) boot_gucs: Vec<(String, String)>,
    /// v4.0: `RwLock` instead of `Mutex` so read-only statements
    /// (SELECT / SHOW outside an active TX) can run in parallel
    /// across connections. The write path takes `.write()`; the
    /// read path takes `.read()` and uses `Engine::execute_readonly`.
    pub(crate) engine: RwLock<Engine>,
    db_path: Option<PathBuf>,
    audit_log: Mutex<AuditLog>,
    audit_path: Option<PathBuf>,
    /// 9.2.0 — with where its bytes sit in the LSN space; see `wal_file`.
    pub(crate) wal: Option<Mutex<wal_file::WalFile>>,
    /// 9.2.0 — this run has written a statement to the WAL, so its
    /// `RUN_START` is there; see `wal_session`.
    wal_run_started: AtomicBool,
    /// 9.2.0 — the sessions whose `SESSION_OPEN` is in the current WAL
    /// file. A checkpoint empties the file and this set with it, so each
    /// session describes itself again in front of its next record;
    /// recovery from the new file would otherwise run that session's
    /// statements in a default one. Changed only under the engine write
    /// lock, which every WAL write and the checkpoint hold.
    pub(crate) wal_sessions_here: Mutex<std::collections::BTreeSet<u32>>,
    /// 9.2.0 — how many WAL files this run has started (checkpoints). A
    /// subscription worker describes its publisher's sessions again in a
    /// new one, as `wal_sessions_here` makes connections do.
    pub(crate) wal_generation: std::sync::atomic::AtomicU64,
    /// 9.2.0 — how far the WAL is known to be on disk: every byte before
    /// this offset was covered by a completed fsync. A commit that needs
    /// its record durable checks it first, so one fsync serves every
    /// commit written before it (`wal::wal_flush_to`). Starts at the
    /// file's length (what recovery read was on disk) and returns to 0
    /// when a checkpoint empties the file.
    pub(crate) wal_durable: Mutex<u64>,
    /// 9.2.0 — an fsync of the WAL failed. What the kernel kept of the
    /// unsynced pages is unknowable after that, so the log is cut back to
    /// `wal_durable` and every later write is refused until a restart;
    /// PostgreSQL PANICs for the same reason.
    pub(crate) wal_poisoned: AtomicBool,
    /// 9.2.0 — where the WAL ended when a failed fsync cut it back, so the
    /// writer of the last bytes can tell they were its own (see
    /// `wal::undo_unsynced_group`).
    pub(crate) wal_cut_from: std::sync::atomic::AtomicU64,
    /// 9.2.0 — the transactions a follower's recovery left open, handed to
    /// the streaming loop; see `replay_wal_into_engine`.
    pub(crate) follower_replay: Mutex<Option<crate::wal_session::ReplayState>>,
    /// v5.4.4 — `try_clone`'d handle to the same underlying WAL
    /// file. The kernel sees both handles as referring to the
    /// same file, so `sync_data` on either flushes the file's
    /// data; **but** `sync_data` does not require exclusive
    /// access, only `&File`. The async-commit flusher uses this
    /// handle to fsync **without holding `wal` mutex** — under a
    /// 5 ms APFS fsync latency a per-write client takes the
    /// mutex for microseconds (`write_all` only) and runs at
    /// non-fsync-bound throughput. Stays `None` when no WAL is
    /// configured. 9.2.0 — replaced with the file when a checkpoint
    /// starts a new one.
    wal_sync_clone: RwLock<Option<Arc<File>>>,
    /// Kept so the path can be reported in error messages; runtime appends go
    /// through `wal` directly.
    wal_path: Option<PathBuf>,
    /// v4.42: commit-barrier queue used by the auto-commit wrap path
    /// (`Op::Query`, `needs_wrap` branch). Dispatch threads push a
    /// `CommitTask` onto `pending` and wait on its `ack` channel;
    /// the first arrival flips `leader_active = true` and drives
    /// the group through `run_leader_commit_round`. Inert when
    /// `wal` is `None` (the wrap path doesn't exist without WAL).
    commit_queue: Mutex<CommitQueueState>,
    /// Optional single password — Redis/Valkey style. `Some` means the
    /// server demands `AUTH <password>` before any non-Ping frame; `None`
    /// means open access (the default).
    password: Option<String>,
    /// v4.2: configured resource limits.
    limits: Limits,
    /// v4.2: live connection counter, used to enforce
    /// `limits.max_connections`. Incremented at accept, decremented
    /// when the handle thread's `ConnectionGuard` drops.
    active_connections: AtomicUsize,
    /// v4.13: observability counters surfaced via /metrics. Cheap
    /// Relaxed atomics — increment from any dispatch site.
    metrics: Arc<observability::Metrics>,
    /// v6.1.4 logical-replication subscriber-worker registry. Each
    /// active subscription has a row mapping its name to a shutdown
    /// flag the worker polls between frame reads. `reconcile_
    /// subscriptions` adds rows when CREATE SUBSCRIPTION runs and
    /// flips the flag when DROP SUBSCRIPTION runs.
    sub_workers: Mutex<BTreeMap<String, Arc<AtomicBool>>>,
    /// v6.1.6 — stable per-cluster identifier used by MAGIC_SUB
    /// cycle detection. Loaded from the `<wal_path>.cluster_id`
    /// sidecar at startup (or `<db_path>.cluster_id` if no wal);
    /// generated randomly on first boot when no sidecar exists.
    /// Servers with neither path get a random `cluster_id` that
    /// only lives for the process lifetime — fine for tests but
    /// not for production replicas. The master sends its
    /// cluster_id in the MAGIC_SUB handshake reply; the subscriber
    /// aborts the link when it equals its own (direct
    /// self-subscription detection). v6.1.6 ships direct-cycle
    /// detection only; indirect cycles (A → B → A through a
    /// chain) need WAL-record-level originator tagging — out of
    /// v6.1 scope.
    pub(crate) cluster_id: u64,
    /// v6.1.8 — `effective_wal_level`. `0` = replica (default,
    /// legacy MAGIC_V1 / MAGIC_V2 followers only); `1` = logical
    /// (MAGIC_SUB subscriptions accepted in addition). Flipped
    /// at runtime via `SET effective_wal_level = 'logical'` /
    /// `SET effective_wal_level = 'replica'` and observable via
    /// `SHOW effective_wal_level`. Initial value comes from the
    /// `SPG_WAL_LEVEL` env var (`logical` / `replica`); defaults
    /// to `replica` so a fresh cluster doesn't expose the
    /// MAGIC_SUB surface until an operator opts in.
    pub(crate) wal_level: AtomicU8,
    /// v4.29: optional failure-injection knobs used by chaos tests.
    /// All branches default-off and skip the check entirely when
    /// the env var wasn't set on startup.
    chaos: ChaosKnobs,
    /// v4.36: follower-side replication lag tracking. Populated by
    /// `replication::run_follower` when this node negotiated the v2
    /// protocol (status frames). On a primary or a v1-only follower
    /// these stay at zero and `/metrics` omits the series.
    pub(crate) lag_state: Arc<replication::LagState>,
    /// v5.1: cold-tier segments queued for lazy preload. Each spec
    /// is parsed from `SPG_PRELOAD_COLD_SEGMENT` at startup; the
    /// first dispatched `Op::Query` checks each unloaded spec for
    /// `(table, index)` existence and, when both are present, reads
    /// the segment file, registers it via `Catalog::load_segment_
    /// bytes`, and wires every PK in the segment as a Cold locator
    /// on the named index. `all_done` short-circuits the per-query
    /// check once every spec has been loaded.
    cold_preload: Vec<ColdPreloadSpec>,
    cold_preload_done: AtomicBool,
    /// v5.2.1: hot-tier byte budget in bytes. Parsed from
    /// `SPG_HOT_TIER_BYTES` at startup; defaults to 4 GiB
    /// (`DEFAULT_HOT_TIER_BYTES`). v5.2.1 ships as measurement only —
    /// the value is exposed via `/metrics` (`spg_hot_tier_bytes_budget`)
    /// alongside the live `Catalog::hot_tier_bytes()` reading
    /// (`spg_hot_tier_bytes_used`) so operators can chart how close
    /// the workload runs to the budget. v5.2.2 wires this as the
    /// freezer wake-up threshold.
    pub(crate) hot_tier_byte_budget: u64,
    /// v5.3.1: paths every cold-tier segment was loaded or written
    /// from. Maps `segment_id` (the value
    /// `Catalog::load_segment_bytes` returned at load time) →
    /// absolute path on disk. The freezer's `persist_segment` and
    /// the `try_lazy_preload_cold` env-var path both populate it;
    /// the manifest writer reads it to build the cold-tier
    /// registry. Held behind a `Mutex` because freezer + dispatch
    /// + snapshot-write can hit it concurrently.
    pub(crate) cold_segment_paths: Mutex<BTreeMap<u32, PathBuf>>,
    /// v6.5.2 — per-pgwire-connection state registry. Each accepted
    /// connection registers a `ConnState` here; the connection
    /// thread updates `current_sql` / `wait_event` / `elapsed_us` /
    /// `in_transaction` during its lifetime, and deregisters on
    /// close. Surfaced through `spg_stat_activity` virtual table via
    /// the engine's registered activity provider.
    pub(crate) connections: RwLock<Vec<Arc<ConnState>>>,
    /// v7.37.15 (r172) — latched true the first time a commit skips
    /// its per-write fsync because the session GUC
    /// `synchronous_commit = off` asked for async commit while the
    /// process default is sync. The always-running flusher watches
    /// this flag and starts emitting periodic durability markers +
    /// fsync once set, bounding the async loss window the same way
    /// `SPG_SYNCHRONOUS_COMMIT=off` mode does (PG wal-writer
    /// semantics). Never cleared — like PG's wal writer, once async
    /// commits exist the periodic flush keeps running.
    pub(crate) async_commit_dirty: AtomicBool,
}

/// v6.5.2 — one row of `spg_stat_activity`'s per-connection state.
/// Lives behind `Arc` so the connection thread keeps one handle and
/// the registry keeps another; both can update the inner atomics
/// without locking.
pub(crate) struct ConnState {
    pub(crate) pid: u32,
    /// v7.39 (round 283) — this connection's TX slot in the shared
    /// engine. The server runs ONE engine; `Engine::execute()` routes
    /// everything through `IMPLICIT_TX` (slot 0), so before this every
    /// connection shared one transaction: a second client's `BEGIN`
    /// answered "a transaction is already open", and a READ COMMITTED
    /// tx could not see another connection's commit because there WAS
    /// no other connection's transaction. The engine has been
    /// multi-slot since v4.41.1 (`execute_in`) and pins it; the server
    /// simply never asked for a slot.
    pub(crate) tx_id: spg_engine::TxId,
    pub(crate) user: String,
    pub(crate) started_at_us: i64,
    pub(crate) current_sql: RwLock<String>,
    /// 0 = idle, 1 = write_lock, 2 = fsync, 3 = group_commit.
    /// String mapping handled at snapshot time.
    pub(crate) wait_event: AtomicU8,
    pub(crate) last_query_start_us: AtomicI64,
    pub(crate) in_transaction: AtomicBool,
    /// v7.17 Phase 2.4 — startup-param `application_name` (or the
    /// last value the client sent via `SET application_name = '...'`).
    /// Session-scoped per PG semantics; SET LOCAL is not honored
    /// because PG itself treats this GUC as session-only.
    pub(crate) application_name: RwLock<String>,
    /// v7.39 (GUC) — the startup-packet `application_name`. RESET /
    /// RESET ALL restore to this (PG's per-session default), not to
    /// the compiled-in empty string.
    pub(crate) startup_app_name: String,
    /// v7.39 (query cancel) — the secret half of BackendKeyData; a
    /// CancelRequest must echo it to trip `cancel_flag`.
    pub(crate) cancel_secret: u32,
    /// v7.39 — set by a matching CancelRequest; every engine
    /// `cancel.check()` checkpoint sees it through the statement's
    /// CancelToken. Reset when the next statement starts (PG: a
    /// between-statements cancel is a no-op).
    pub(crate) cancel_flag: AtomicBool,
    /// v7.39 (round 318, V51) — set by `pg_terminate_backend` /
    /// `KILL CONNECTION`. The connection loop checks it before reading the
    /// next message and answers PG's FATAL before closing.
    pub(crate) terminate: AtomicBool,
    /// v7.39 (round 319, V52) — the peer's address. `pg_stat_activity`'s
    /// client_addr / client_port and `SHOW PROCESSLIST`'s Host used to be
    /// NULL / a hardcoded "localhost" because nothing remembered it.
    /// `None` on a connection with no TCP peer.
    pub(crate) client_addr: Option<std::net::SocketAddr>,
    /// v7.39 (round 319, V52) — the database this connection named
    /// (pgwire startup param / mysql handshake + COM_INIT_DB). Empty when
    /// the client named none, which both wires report as NULL.
    pub(crate) database: std::sync::RwLock<String>,
    /// v7.39 (round 318, V51) — a clone of this connection's socket, used
    /// ONLY to shut the read half down so a connection parked in `read()`
    /// wakes up and notices `terminate`. The write half stays open so it
    /// can still send the FATAL. `None` when the handle could not be
    /// cloned; the flag is then seen at the next statement boundary.
    pub(crate) sock: Option<std::net::TcpStream>,
    /// v7.39 (round 222) — LISTEN/NOTIFY per-connection delivery queue:
    /// (channel, payload, sending pid). Whichever connection reaches a
    /// statement boundary first drains the engine's committed
    /// notifications and puts each on the queue of every connection that
    /// LISTENs on its channel; each connection then flushes its own queue
    /// as 'A' NotificationResponse messages at its next statement
    /// boundary. Until 9.2.0 every notification went to every connection,
    /// named with the RECEIVER's pid.
    pub(crate) notify_queue: std::sync::Mutex<Vec<(String, String, u32)>>,
    /// 9.0.5 — this connection has an open transaction whose `BEGIN` has
    /// NOT been written to the WAL yet.
    ///
    /// PostgreSQL assigns no transaction id and writes no WAL for a
    /// transaction that never writes, so `BEGIN; SELECT …; COMMIT;`
    /// costs it two round trips and no disk. SPG logged the `BEGIN` and
    /// the `COMMIT` and fsynced at the commit, which an ORM pays on
    /// every read it wraps in a transaction — measured at one client,
    /// 863 tps against PostgreSQL's 4,511 for the same shape, and the
    /// whole difference came back when `synchronous_commit` was turned
    /// off.
    ///
    /// So the `BEGIN` is held here instead, and written only when the
    /// transaction produces its first record. Per CONNECTION, not in a
    /// map keyed by transaction slot: slots are reused, and a
    /// connection that dies mid-transaction would leave an entry that
    /// prefixes the NEXT connection's autocommit write with a `BEGIN`
    /// no `COMMIT` ever follows — replay would roll that write back.
    pub(crate) tx_unlogged: AtomicBool,
    /// 9.2.0 — this connection has described itself in the WAL, so its
    /// end is logged (`SESSION_CLOSE`). Whether the CURRENT file holds
    /// that description is `ServerState::wal_sessions_here`: a
    /// checkpoint starts a new file. Set once the record has actually
    /// been written; see `wal_session`.
    pub(crate) wal_session_open: AtomicBool,
    /// 9.2.0 — the open transaction's `BEGIN` is in the WAL, so its end
    /// has to be too: a COMMIT that failed, or a transaction the
    /// connection abandoned, is closed with a logged `ROLLBACK`.
    pub(crate) tx_logged: AtomicBool,
    /// 9.2.0 — the open transaction has logged more than its `BEGIN`, so
    /// its COMMIT is a durability point. One that logged nothing else
    /// (a REPEATABLE READ reader) closes without an fsync.
    pub(crate) tx_wrote: AtomicBool,
}

/// 9.0.5 — which end of a transaction a statement is, for the WAL.
///
/// Text, not the AST: this runs per statement on the connection's
/// thread, and the parse has already happened upstream. The first word
/// is what PostgreSQL's own `BEGIN` / `COMMIT` / `END` / `ROLLBACK`
/// spellings differ in; `ROLLBACK TO SAVEPOINT` is deliberately NOT a
/// close, because the transaction it names is still open.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TxEdge {
    Opens,
    Closes,
    Neither,
}

pub(crate) fn wal_tx_edge(sql: &str) -> TxEdge {
    let lower = sql.trim_start().to_ascii_lowercase();
    let mut words = lower.split(|c: char| c.is_whitespace() || c == ';' || c == '(');
    let first = words.next().unwrap_or("");
    match first {
        "begin" | "start" => TxEdge::Opens,
        "commit" | "end" | "abort" => TxEdge::Closes,
        "rollback" => {
            // `ROLLBACK TO [SAVEPOINT] x` unwinds to a savepoint and
            // leaves the transaction open.
            if words.find(|w| !w.is_empty()) == Some("to") {
                TxEdge::Neither
            } else {
                TxEdge::Closes
            }
        }
        _ => TxEdge::Neither,
    }
}

#[cfg(test)]
mod tx_edge_tests {
    use super::{TxEdge, wal_tx_edge};

    fn opens(s: &str) -> bool {
        wal_tx_edge(s) == TxEdge::Opens
    }
    fn closes(s: &str) -> bool {
        wal_tx_edge(s) == TxEdge::Closes
    }

    #[test]
    fn the_spellings_postgresql_accepts() {
        for s in [
            "BEGIN",
            "begin;",
            "BEGIN ISOLATION LEVEL REPEATABLE READ",
            "START TRANSACTION",
            "  begin work ",
        ] {
            assert!(opens(s), "{s:?} opens a transaction");
        }
        for s in ["COMMIT", "commit;", "END", "END WORK", "ROLLBACK", "ABORT"] {
            assert!(closes(s), "{s:?} closes one");
        }
        // These leave the transaction open, so the deferred BEGIN must
        // not be discarded on them.
        for s in [
            "ROLLBACK TO SAVEPOINT s",
            "ROLLBACK TO s",
            "SAVEPOINT s",
            "RELEASE SAVEPOINT s",
            "SELECT 1",
            "INSERT INTO t VALUES (1)",
        ] {
            assert!(!opens(s) && !closes(s), "{s:?} is neither end");
        }
    }
}

impl ConnState {
    pub(crate) fn elapsed_us(&self) -> i64 {
        let start = self.last_query_start_us.load(Ordering::Relaxed);
        if start == 0 {
            return 0;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map_or(0, |d| d.as_micros() as i64);
        (now - start).max(0)
    }

    pub(crate) fn wait_event_str(&self) -> &'static str {
        match self.wait_event.load(Ordering::Relaxed) {
            1 => "write_lock",
            2 => "fsync",
            3 => "group_commit",
            _ => "",
        }
    }

    /// v7.37.14 (B6.3) — PG-style wait_event_type categorisation.
    /// Maps the SPG wait_event enum to PG's high-level wait
    /// categories so monitoring dashboards built against
    /// `pg_stat_activity` queries work against SPG without per-
    /// product translation.
    pub(crate) fn wait_event_type_str(&self) -> &'static str {
        match self.wait_event.load(Ordering::Relaxed) {
            1 => "Lock", // write_lock — engine RwLock contention
            2 => "IO",   // fsync — WAL durability stall
            3 => "IPC",  // group_commit — leader/follower coordination
            _ => "",     // idle / no wait
        }
    }
}

/// v6.5.2 — global handle to `ServerState` so the engine's
/// `activity_provider` callback (a bare fn pointer that can't
/// capture state) can read from the live registry. Set once at
/// startup before any connection is accepted; read on every
/// `SELECT * FROM spg_stat_activity`.
pub(crate) static ACTIVITY_STATE: std::sync::OnceLock<Arc<ServerState>> =
    std::sync::OnceLock::new();

/// v6.5.3 — Engine-registered audit-chain provider. Snapshots
/// every entry in the live AuditLog as an `AuditRow`.
pub(crate) fn audit_chain_snapshot() -> Vec<spg_engine::AuditRow> {
    let Some(state) = ACTIVITY_STATE.get() else {
        return Vec::new();
    };
    let Ok(log) = state.audit_log.lock() else {
        return Vec::new();
    };
    log.entries()
        .iter()
        .map(|e| spg_engine::AuditRow {
            seq: i64::try_from(e.seq).unwrap_or(i64::MAX),
            ts_ms: i64::try_from(e.ts_ms).unwrap_or(i64::MAX),
            prev_hash_hex: hex_encode(&e.prev_hash),
            entry_hash_hex: hex_encode(&e.hash),
            sql: e.sql.clone(),
        })
        .collect()
}

/// v6.5.3 — Engine-registered chain verifier. Returns
/// `(verified_count, broken_at_seq)` — broken_at_seq is `-1` on
/// a clean chain (or empty log).
pub(crate) fn audit_verify_snapshot() -> (i64, i64) {
    let Some(state) = ACTIVITY_STATE.get() else {
        return (0, -1);
    };
    let Ok(log) = state.audit_log.lock() else {
        return (0, -1);
    };
    let n = log.entries().len() as i64;
    match log.verify() {
        Ok(()) => (n, -1),
        Err(spg_audit::AuditError::BrokenChain { seq })
        | Err(spg_audit::AuditError::HashMismatch { seq })
        | Err(spg_audit::AuditError::InvalidUtf8 { seq }) => (
            i64::try_from(seq).unwrap_or(i64::MAX),
            i64::try_from(seq).unwrap_or(i64::MAX),
        ),
        Err(_) => (0, 0),
    }
}

/// v6.5.6 — slow-query log callback wired into the engine. Emits
/// a single structured log line per crossing.
pub(crate) fn log_slow_query(sql: &str, elapsed_us: u64) {
    let elapsed_str = elapsed_us.to_string();
    observability::log_event(
        "warn",
        "slow_query",
        &[("elapsed_us", &elapsed_str), ("sql", sql)],
    );
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0xf) as usize] as char);
    }
    out
}

// v7.39 (round 318, V51) — diagnostics the connection-control hook raised
// while evaluating the CALLING connection's statement. The hook runs on
// that connection's thread (it is called from inside the engine's
// evaluation), so a thread-local reaches the right wire session; pgwire
// drains it alongside the engine's own notices.
thread_local! {
    static PENDING_WARNINGS: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

pub(crate) fn take_host_warnings() -> Vec<String> {
    PENDING_WARNINGS.with(|w| core::mem::take(&mut *w.borrow_mut()))
}

/// v7.39 (round 318, V51) — the `BackendSignalFn` the engine calls for
/// `pg_cancel_backend` / `pg_terminate_backend` / `KILL`. Returns whether a
/// live connection carries that id; an unknown id also raises PG's warning.
///
/// Cancel just trips the target's cancel flag — every engine cancel
/// checkpoint sees it through the statement's token, and a connection that
/// is between statements clears the flag before its next one, so an
/// idle-time cancel is the no-op PG makes it. Terminate additionally
/// latches `terminate` and shuts the target's READ half down, which wakes
/// it out of a blocking read while leaving it able to send its FATAL.
pub(crate) fn signal_backend(pid: u32, terminate: bool) -> bool {
    let Some(state) = ACTIVITY_STATE.get() else {
        return false;
    };
    let Ok(conns) = state.connections.read() else {
        return false;
    };
    let Some(c) = conns.iter().find(|c| c.pid == pid) else {
        PENDING_WARNINGS.with(|w| {
            w.borrow_mut()
                .push(format!("PID {pid} is not a PostgreSQL backend process"));
        });
        return false;
    };
    c.cancel_flag.store(true, Ordering::Relaxed);
    if terminate {
        c.terminate.store(true, Ordering::Relaxed);
        if let Some(sock) = &c.sock {
            let _ = sock.shutdown(std::net::Shutdown::Read);
        }
    }
    true
}

/// v6.5.2 — Engine-registered activity provider. Snapshots the
/// live `connections` registry into the `ActivityRow` shape the
/// engine renders.
/// v7.39 (round 474) — the background workers this process actually
/// started, in boot order.
///
/// pg_stat_activity listed client connections and nothing else, so SPG's
/// own workers — the ones holding the engine write lock, which is exactly
/// what an operator wants to see when a statement stalls — were invisible.
/// PG18 lists eight beside the single client backend on an idle server.
///
/// Registered at the CALL sites, not inside each `spawn`, because that is
/// where the return value says whether the thread really started: a
/// freezer disabled by env, or an autovacuum worker gated off, must not
/// appear. Nothing SPG does not run is listed — the point is to report
/// this process, not to imitate PG's process table.
pub(crate) static BACKGROUND_WORKERS: std::sync::OnceLock<Vec<&'static str>> =
    std::sync::OnceLock::new();

/// v7.39 (round 317, V36) — publish what this connection is running,
/// and stop publishing it when the statement ends.
///
/// 9.0.4 — used by BOTH wires. It lived in `mysqlwire` and its doc said
/// a pgwire connection kept these honest "the way a pgwire connection
/// does"; the PostgreSQL wire set `current_sql` and never cleared it, so
/// every live connection read `active` for as long as it stayed open and
/// no connection could ever be `idle` or `idle in transaction`.
/// Measured against PostgreSQL 18.6, which reports both.
///
/// RAII, so an error return clears the slot too.
pub(crate) struct StatementScope<'a> {
    conn: &'a std::sync::Arc<ConnState>,
}

impl<'a> StatementScope<'a> {
    pub(crate) fn begin(conn: &'a std::sync::Arc<ConnState>, sql: &str) -> Self {
        if let Ok(mut g) = conn.current_sql.write() {
            g.clear();
            g.push_str(sql);
        }
        conn.last_query_start_us
            .store(crate::pgwire::wallclock_unix_micros(), Ordering::Relaxed);
        Self { conn }
    }

    /// 9.2.0 — the statement is over as far as anyone can observe: called
    /// before its answer goes to the client. PostgreSQL reports a backend
    /// idle before it sends ReadyForQuery, so a client that reads the
    /// answer and then asks `pg_stat_activity` from another connection
    /// sees `idle` / `idle in transaction`. Ending only when the scope
    /// dropped — after the write — let that other connection still read
    /// `active`. Idempotent; the drop does it again for every path that
    /// returns without answering.
    pub(crate) fn finish(&self) {
        if let Ok(mut g) = self.conn.current_sql.write() {
            g.clear();
        }
        self.conn.last_query_start_us.store(0, Ordering::Relaxed);
    }
}

impl Drop for StatementScope<'_> {
    fn drop(&mut self) {
        self.finish();
    }
}

pub(crate) fn activity_snapshot() -> Vec<spg_engine::ActivityRow> {
    let Some(state) = ACTIVITY_STATE.get() else {
        return Vec::new();
    };
    let Ok(conns) = state.connections.read() else {
        return Vec::new();
    };
    let mut out: Vec<spg_engine::ActivityRow> = conns
        .iter()
        .map(|c| {
            let current_sql = c.current_sql.read().map(|g| g.clone()).unwrap_or_default();
            let application_name = c
                .application_name
                .read()
                .map(|g| g.clone())
                .unwrap_or_default();
            spg_engine::ActivityRow {
                pid: c.pid,
                user: c.user.clone(),
                client_addr: c
                    .client_addr
                    .map(|a| a.ip().to_string())
                    .unwrap_or_default(),
                // PG reports -1 for a connection with no TCP port (its unix
                // socket case); measured on PG 18.4.
                client_port: c.client_addr.map_or(-1, |a| i32::from(a.port())),
                database: c.database.read().map(|g| g.clone()).unwrap_or_default(),
                started_at_us: c.started_at_us,
                current_sql,
                wait_event_type: c.wait_event_type_str().to_string(),
                wait_event: c.wait_event_str().to_string(),
                elapsed_us: c.elapsed_us(),
                // 9.0.4 — the slot, so the engine can say whether this
                // connection is in a transaction and when it began. The
                // flag below is only ever written by the MySQL wire.
                tx_id: Some(c.tx_id),
                in_transaction: c.in_transaction.load(Ordering::Relaxed),
                application_name,
                backend_type: "client backend".into(),
            }
        })
        .collect();
    // The workers this process actually started, after the connections —
    // PG's own ordering is unspecified, and a client that cares sorts.
    // Their pids are synthetic: SPG runs threads, and a thread id is not
    // the process id every row would otherwise carry.
    if let Some(workers) = BACKGROUND_WORKERS.get() {
        for (i, name) in workers.iter().enumerate() {
            out.push(spg_engine::ActivityRow::background(
                u32::try_from(i + 1).unwrap_or(u32::MAX),
                name,
            ));
        }
    }
    out
}

/// Default `SPG_HOT_TIER_BYTES` when the env var is unset / invalid —
/// 4 GiB, matching the `V5_DESIGN.md` L2 row for v5.2.
pub(crate) const DEFAULT_HOT_TIER_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// v5.1: one entry in the `SPG_PRELOAD_COLD_SEGMENT` queue —
/// `table:index:path`. Loaded once and never reloaded; `loaded`
/// goes from false → true atomically.
struct ColdPreloadSpec {
    table: String,
    index: String,
    path: PathBuf,
    loaded: AtomicBool,
}

fn parse_optional_path(arg: Option<String>) -> Option<PathBuf> {
    arg.filter(|s| !s.is_empty() && s != "-").map(PathBuf::from)
}

/// Resolve a path setting from (CLI arg | env var) — CLI wins, env fills in
/// when the CLI slot is omitted (or passed as `-`).
/// v7.40.11 — pull `-c name=value` out of the argument list.
///
/// Three spellings, all of which `postgres` takes: `-c name=value` as
/// two arguments (what `docker run … -c work_mem=64MB` produces),
/// `-cname=value` joined, and `--name=value`. Everything else stays
/// positional, in order, so the address and the three paths land where
/// they always did.
///
/// `--replay-only` has no `=`, so the long form cannot swallow it.
fn split_boot_settings(raw: Vec<String>) -> (Vec<(String, String)>, Vec<String>) {
    let mut gucs: Vec<(String, String)> = Vec::new();
    let mut rest: Vec<String> = Vec::new();
    let mut it = raw.into_iter();
    while let Some(a) = it.next() {
        if a == "-c" {
            match it.next() {
                Some(pair) => push_boot_setting(&pair, &mut gucs),
                None => {
                    eprintln!("spg-server: fatal: -c needs a name=value argument");
                    std::process::exit(1);
                }
            }
        } else if let Some(pair) = a.strip_prefix("-c") {
            push_boot_setting(pair, &mut gucs);
        } else if let Some(pair) = a.strip_prefix("--")
            && pair.contains('=')
        {
            push_boot_setting(pair, &mut gucs);
        } else {
            rest.push(a);
        }
    }
    (gucs, rest)
}

fn push_boot_setting(pair: &str, into: &mut Vec<(String, String)>) {
    match pair.split_once('=') {
        // 8.0.2 — a hyphen in the NAME is an underscore.
        //
        // The name was taken verbatim, so `--work-mem=64MB` asked for a
        // GUC called `work-mem`, which does not exist, and the container
        // exited 1. Reported by sentori as §3.14 still open after the
        // 7.40.11 fix, and our v8.0.1 note's claim that "all three of
        // PostgreSQL's spellings are accepted" was wrong.
        //
        // Measured on PG 18.6, one container per row, `SHOW work_mem`
        // read back after boot:
        //
        //   --work-mem=64MB     started, work_mem=64MB
        //   --work_mem=64MB     started, work_mem=64MB
        //   -c work-mem=64MB    started, work_mem=64MB
        //
        // So the conversion is not a property of the long form: PG takes
        // either separator in either spelling. The VALUE is untouched —
        // `--search_path=a-b` names a schema, not a GUC.
        Some((k, v)) if !k.is_empty() => into.push((k.replace('-', "_"), v.to_string())),
        _ => {
            eprintln!("spg-server: fatal: expected name=value, got {pair:?}");
            std::process::exit(1);
        }
    }
}

fn resolve_path(cli: Option<String>, env_key: &str) -> Option<PathBuf> {
    parse_optional_path(cli).or_else(|| {
        env::var(env_key)
            .ok()
            .and_then(|s| parse_optional_path(Some(s)))
    })
}

/// v7.38 (read01 P5.25) — process-startup hardening. Pins LC_NUMERIC to the
/// C locale (so any linked C code formats numbers with a '.' decimal even
/// under a comma-decimal ambient locale — Rust itself already defaults to C)
/// and warns when the server runs as root. We warn rather than refuse:
/// containers routinely run as root and a hard refusal would break
/// zero-change deployments; the warning still nudges operators toward a
/// dedicated unprivileged user.
#[cfg(unix)]
#[allow(unsafe_code)]
fn startup_hardening() {
    // SAFETY: `setlocale` and `geteuid` are async-signal-safe libc calls with
    // no aliasing or lifetime concerns; the `c"C"` literal is a valid
    // NUL-terminated string with 'static lifetime.
    unsafe {
        libc::setlocale(libc::LC_NUMERIC, c"C".as_ptr());
        if libc::geteuid() == 0 {
            eprintln!(
                "[spg] warning: running as root is discouraged; run as a dedicated \
                 unprivileged user so a database compromise can't escalate to the host."
            );
        }
    }
}

#[cfg(not(unix))]
fn startup_hardening() {}

/// 9.0.4 — give this process its own random streams.
///
/// The engine's PRNG started every thread from compile-time constants,
/// so nothing in a stream came from the process it ran in: two servers
/// started from the same image answered `gen_random_uuid()` with the
/// same uuid, and a restarted one handed out the sequence it had handed
/// out before. Measured against PostgreSQL 18.6, which answers
/// differently on every start; every published SPG image from 7.40.11
/// to 9.0.3 repeats. A `gen_random_uuid()` primary key — sentori's
/// `events.id` — collides on the first write after a bounce.
///
/// `SPG_TEST_RANDOM_SEED` keeps its meaning: a suite that pins the seed
/// wants the fixed streams, and this would undo the pin.
fn seed_process_random() {
    if env::var_os("SPG_TEST_RANDOM_SEED").is_some() {
        return;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    spg_engine::seed_process_random(nanos ^ (u64::from(std::process::id()) << 32));
}

fn main() {
    // v7.38 (read01 P5.25) — startup hardening: pin LC_NUMERIC=C and warn on
    // running as root.
    startup_hardening();
    seed_process_random();
    // v6.10.4 — peek for `--replay-only` before parsing the
    // positional addr arg. The flag re-targets the boot path:
    // load the catalog snapshot + replay the WAL into the
    // engine, then exit 0 without ever opening a listener.
    // Useful for ops "did the WAL replay cleanly?" smoke tests
    // and for sandboxed forensic restores.
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let replay_only = raw_args.iter().any(|a| a == "--replay-only");
    // v7.40.11 — `-c name=value`, PostgreSQL's own spelling, and the
    // documented way to set a server GUC in its image. `command:` in a
    // compose file carries exactly this.
    //
    // Every argument was positional, so `-c` landed in `db_path` and
    // the setting in `audit_path`; the container then died with
    // `spg-server: fatal: invalid socket address` — a message naming
    // the wrong component, so an operator looks at ports for a cause
    // that is an unrecognised argument. Reported against 7.40.9
    // (sentori §3.14). With §3.13 it meant there was NO way at all to
    // change a setting for a deployment rather than one session.
    let (boot_gucs, positional) = split_boot_settings(raw_args);
    let mut args = positional.into_iter().filter(|a| a != "--replay-only");
    let addr = args
        .next()
        .or_else(|| env::var("SPG_ADDR").ok())
        .unwrap_or_else(|| DEFAULT_ADDR.to_string());
    let db_path = resolve_path(args.next(), "SPG_DB");
    let audit_path = resolve_path(args.next(), "SPG_AUDIT");
    let wal_path = resolve_path(args.next(), "SPG_WAL");
    // No CLI slot for the password — it lives in env only so it doesn't
    // leak into shell history / process listings (`ps`). Matches the
    // Valkey/Redis convention.
    let password = env::var("SPG_PASSWORD").ok().filter(|s| !s.is_empty());
    let limits = Limits {
        max_connections: parse_env_usize("SPG_MAX_CONNECTIONS"),
        max_query_rows: parse_env_usize("SPG_MAX_QUERY_ROWS"),
        // Zero is meaningful here — see `parse_env_u64_allow_zero`.
        max_query_bytes: parse_env_u64_allow_zero("SPG_MAX_QUERY_BYTES"),
        query_timeout_ms: parse_env_u64("SPG_QUERY_TIMEOUT_MS"),
        max_query_ns: parse_env_u64("SPG_MAX_QUERY_NS"),
        idle_timeout_sec: parse_env_u64("SPG_IDLE_TIMEOUT_SEC"),
        // v7.37.7 (mailrs cascade 4 cycle disable signal) — slowlog
        // is OFF by default in v7.37.6 and earlier, which is how 25
        // budget-breach queries on a single prod cycle remained
        // invisible to the SPG service log. v7.37.7 makes the
        // **default 1000ms** so any prod deploy automatically captures
        // slow queries without operator opt-in. Explicit unsets are
        // still possible via `SPG_SLOW_QUERY_LOG_MS=0`.
        //
        // v7.37.16 — and now they actually are. `parse_env_u64` drops a
        // zero, so `=0` arrived as `None`, `.or(Some(1000))` restored the
        // one-second default, and the operator who had just turned the
        // slowlog off kept getting it. The comment above and
        // `docs/SPG_TUNABLES.md` had promised otherwise since v7.37.7.
        //
        // Reading the zero also has to mean OFF rather than ZERO: the
        // consumer multiplies to microseconds and compares, so a literal
        // `Some(0)` would log EVERY query — the opposite of the request.
        // `None` is what the slow-query guard reads as "no threshold".
        //
        // Same shape as SPG_MAX_QUERY_BYTES=0 (round 996): a knob whose
        // zero is a setting cannot be read by a parser that treats zero as
        // absence. Those two are the only knobs in this table where zero
        // means something; the timeouts and intervals below keep the
        // zero-is-unset reading, which is right for them.
        slow_query_log_ms: match parse_env_u64_allow_zero("SPG_SLOW_QUERY_LOG_MS") {
            Some(0) => None,
            Some(n) => Some(n),
            None => Some(1000),
        },
        wal_min_free_bytes: parse_env_u64("SPG_WAL_MIN_FREE_BYTES"),
        shutdown_deadline_sec: parse_env_u64("SPG_SHUTDOWN_DEADLINE_SEC"),
    };
    install_shutdown_handlers();
    if replay_only {
        if let Err(e) = run_replay_only(db_path, wal_path) {
            eprintln!("spg-server: replay-only fatal: {e}");
            process::exit(1);
        }
        eprintln!("spg-server: --replay-only complete; exiting 0");
        return;
    }
    if let Err(e) = run(
        &addr, db_path, audit_path, wal_path, password, limits, boot_gucs,
    ) {
        eprintln!("spg-server: fatal: {e}");
        process::exit(1);
    }
}

/// v6.10.4 — `--replay-only` boot path. Restores the catalog
/// snapshot at `db_path` (if any) + replays the WAL at
/// `wal_path` (if any) into the engine, then returns. No
/// listener, no audit chain, no replication. The success
/// criterion is "no error reached this layer" — the catalog
/// is dropped at fn exit. Sandboxed by design: a WAL containing
/// poisonous SQL still bubbles up the exec error here, but
/// can't push state into a live deployment.
fn run_replay_only(db_path: Option<PathBuf>, wal_path: Option<PathBuf>) -> std::io::Result<()> {
    let mut engine = match db_path.as_deref() {
        Some(p) if p.exists() => {
            let bytes = fs::read(p)?;
            let engine = Engine::restore_envelope(&bytes)
                .map_err(|e| std::io::Error::other(format!("restore: {e}")))?;
            eprintln!(
                "spg-server: --replay-only restored {} table(s) from {}",
                engine.catalog().table_count(),
                p.display()
            );
            engine
        }
        _ => Engine::new(),
    };
    if let Some(w) = wal_path.as_deref() {
        if w.exists() {
            let wal_bytes = fs::read(w)?;
            let applied = replay_wal_bytes(&wal_bytes, &mut engine)?;
            eprintln!(
                "spg-server: --replay-only applied {applied} WAL record(s) from {}",
                w.display()
            );
        } else {
            eprintln!(
                "spg-server: --replay-only WAL path {} doesn't exist; nothing to replay",
                w.display()
            );
        }
    }
    // Final sanity: take a snapshot so the in-memory state has
    // been exercised through the serialise path before exit.
    let _ = engine.snapshot();
    Ok(())
}

/// Read a usize from `env_key`; non-positive / unparseable / unset
/// becomes `None` (= unlimited). Used by the v4.2 limits envs.
fn parse_env_usize(env_key: &str) -> Option<usize> {
    env_resolve(env_key)
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
}

fn parse_env_u64(env_key: &str) -> Option<u64> {
    u64_from_raw(env_resolve(env_key), false)
}

/// The parse both readers share, taking the raw value so the ZERO rule is
/// testable without touching the process environment.
///
/// `allow_zero` false drops a zero, which reads as "unset" for a timeout
/// or an interval. True keeps it, for the knobs where zero is a setting.
fn u64_from_raw(raw: Option<String>, allow_zero: bool) -> Option<u64> {
    raw.and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&n| allow_zero || n > 0)
}

/// v7.37 (round 996) — [`parse_env_u64`] for the knobs where an explicit
/// zero is a SETTING rather than the absence of one.
///
/// `parse_env_u64` drops zero, which reads as "unset" for a timeout or an
/// interval and is right for those. It is wrong for the query budget:
/// `QueryBytesExceeded` tells the operator "set SPG_MAX_QUERY_BYTES to
/// raise, 0 to disable", and the code below it has a `Some(0) => None`
/// arm to honour that — but the zero never survived the parser, so the
/// arm was unreachable and `=0` silently left the 256 MiB default in
/// place. Measured: `SPG_MAX_QUERY_BYTES=1` refuses a 5000-row scan with
/// `max_query_bytes=1`, so the value does reach the engine; `=0` reports
/// `max_query_bytes=268435456`, the default it was supposed to remove.
///
/// An escape hatch named in an error message has to work, or the message
/// sends the reader in a circle.
fn parse_env_u64_allow_zero(env_key: &str) -> Option<u64> {
    u64_from_raw(env_resolve(env_key), true)
}

/// v7.37.16 — the slow-query floor, on PG's `log_min_duration_statement`
/// scale: a negative disables the log, `0` reports every statement, and a
/// positive value is the millisecond floor. Returns microseconds, the unit
/// the engine compares against, or `None` when the log is off.
///
/// The reader this replaces parsed the value as `u64`, so SPG had no off
/// switch at all: a negative failed to parse and fell back to the same
/// 100 ms as an unset variable. PG has had one since 8.4, and the tunables
/// table claimed a `0` (off) default this knob has never had — its zero
/// reports everything, exactly as PG's does.
///
/// Takes the raw value so the scale is testable without the process
/// environment, matching [`u64_from_raw`].
fn slow_query_threshold_us_from_raw(raw: Option<String>) -> Option<u64> {
    let ms: i64 = raw
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(100);
    // try_from fails on exactly the negatives, which are the off switch.
    u64::try_from(ms).ok().map(|ms| ms.saturating_mul(1_000))
}

#[cfg(test)]
mod env_knob_tests {
    use super::u64_from_raw;

    /// r996 — `SPG_MAX_QUERY_BYTES=0` did not disable the query budget.
    ///
    /// `QueryBytesExceeded` tells the operator "0 to disable" and the
    /// wiring has a `Some(0) => None` arm to honour it, but the reader
    /// filtered zero away first, so the arm could not be reached and the
    /// 256 MiB default stayed on. Measured against a live server before
    /// the fix: `=1` refused a 5000-row scan citing `max_query_bytes=1`,
    /// so the value did arrive; `=0` refused a large query citing
    /// `max_query_bytes=268435456`, the default it was meant to remove.
    ///
    /// Pinned on the shared parse rather than end to end, because an
    /// end-to-end pin would have to allocate past the DEFAULT ceiling —
    /// a quarter of a gigabyte — to tell the two behaviours apart, and
    /// would pass with the bug present at any smaller size.
    #[test]
    fn an_explicit_zero_survives_only_where_zero_is_a_setting() {
        let zero = Some("0".to_string());
        assert_eq!(
            u64_from_raw(zero.clone(), true),
            Some(0),
            "a knob whose zero means 'disable' must receive the zero"
        );
        assert_eq!(
            u64_from_raw(zero, false),
            None,
            "a knob whose zero means 'unset' keeps dropping it"
        );
        // The rest of the surface is unchanged by the split.
        assert_eq!(u64_from_raw(Some(" 42 ".into()), false), Some(42));
        assert_eq!(u64_from_raw(Some(" 42 ".into()), true), Some(42));
        assert_eq!(u64_from_raw(Some("not a number".into()), true), None);
        assert_eq!(u64_from_raw(None, true), None);
    }

    /// r1016 — the slowlog's zero means OFF, and the default means ON.
    ///
    /// `SPG_SLOW_QUERY_LOG_MS=0` had been documented as the way to turn the
    /// slowlog off since v7.37.7, in both the code comment and
    /// `docs/SPG_TUNABLES.md`. It did not work: the zero was dropped by the
    /// reader, `.or(Some(1000))` put the one-second default back, and the
    /// operator kept the logging they had just disabled.
    ///
    /// Reading the zero is only half of it — it has to become `None`, not
    /// `Some(0)`. The consumer multiplies to microseconds and compares
    /// `elapsed >= threshold`, so `Some(0)` would log every query, which is
    /// the opposite of what was asked for. This pins all three cases.
    #[test]
    fn the_slowlog_threshold_reads_zero_as_off_and_unset_as_default() {
        let resolve = |raw: Option<&str>| -> Option<u64> {
            match u64_from_raw(raw.map(str::to_string), true) {
                Some(0) => None,
                Some(n) => Some(n),
                None => Some(1000),
            }
        };
        assert_eq!(resolve(Some("0")), None, "an explicit zero is OFF");
        assert_eq!(resolve(None), Some(1000), "unset keeps the default on");
        assert_eq!(resolve(Some("250")), Some(250), "a value is itself");
    }

    /// v7.38.18 (S1) — `SPG_LC_COLLATE` and the locale variables it sits
    /// in front of.
    ///
    /// This decides how a customer's database sorts every text column
    /// that declares no collation of its own, which makes it the widest
    /// switch in the register. It arrived unexercised, like the three
    /// PG-spelled aliases above it and for the same reason: the code
    /// that reads it is a `main.rs` free function with no seam.
    ///
    /// So the ORDER is the seam. `initdb` reads `LC_ALL`, then
    /// `LC_COLLATE`, then `LANG`, which is POSIX's precedence, and
    /// `SPG_LC_COLLATE` goes in front so a deployer can say it without
    /// touching the process locale.
    #[test]
    fn the_locale_variables_are_read_in_initdbs_order() {
        use super::pick_collation_env;

        let only = |k: &'static str| move |q: &str| (q == k).then(|| "en_US.utf8".to_string());
        for k in ["SPG_LC_COLLATE", "LC_ALL", "LC_COLLATE", "LANG"] {
            assert_eq!(
                pick_collation_env(only(k)).as_deref(),
                Some("en_US.utf8"),
                "{k} alone must be read"
            );
        }

        // Precedence, stated as a chain: each name beats every name
        // after it. Without this the test would pass on an
        // implementation that read them in any order at all.
        let all = |q: &str| match q {
            "SPG_LC_COLLATE" => Some("aa".to_string()),
            "LC_ALL" => Some("bb".to_string()),
            "LC_COLLATE" => Some("cc".to_string()),
            "LANG" => Some("dd".to_string()),
            _ => None,
        };
        assert_eq!(pick_collation_env(all).as_deref(), Some("aa"));
        assert_eq!(
            pick_collation_env(|q: &str| match q {
                "LC_ALL" => Some("bb".to_string()),
                "LC_COLLATE" => Some("cc".to_string()),
                "LANG" => Some("dd".to_string()),
                _ => None,
            })
            .as_deref(),
            Some("bb")
        );
        assert_eq!(
            pick_collation_env(|q: &str| match q {
                "LC_COLLATE" => Some("cc".to_string()),
                "LANG" => Some("dd".to_string()),
                _ => None,
            })
            .as_deref(),
            Some("cc")
        );

        // An empty or blank value is not a value: a container that
        // exports `LANG=` must fall through to the next name, not
        // record the empty string as a collation.
        assert_eq!(
            pick_collation_env(|q: &str| match q {
                "LC_ALL" => Some("   ".to_string()),
                "LANG" => Some("en_US.utf8".to_string()),
                _ => None,
            })
            .as_deref(),
            Some("en_US.utf8")
        );

        // Nothing set leaves the database at `C`, which is every
        // container that sets no locale and every database written
        // before this existed.
        assert_eq!(pick_collation_env(|_: &str| None), None);
    }

    /// v7.38.18 (G5) — the four switches that decide durability and
    /// where data lands, each of which the register listed as exercised
    /// by nothing.
    ///
    /// Being ignored costs a log line for a `*_TRACE` switch and a
    /// little speed for a tuning one. These four cost something else: a
    /// database that stops reclaiming dead rows, a sync weaker than the
    /// one that was asked for, a freezer switched off by an operator
    /// trying to leave it on, and a spilling sort filling a disk nobody
    /// chose.
    #[test]
    fn the_durability_switches_read_what_an_operator_wrote() {
        use super::{
            AUTOVACUUM_ENV, FREEZER_DISABLE_ENV, WAL_FULLFSYNC_ENV, autovacuum_enabled_from,
            freezer_disabled_from, wal_fullfsync_from,
        };

        // The names, because a switch is a name and a decision and a
        // typo in the name is silent -- the variable an operator sets is
        // simply never found. Each call site reads the const beside it.
        assert_eq!(AUTOVACUUM_ENV, "SPG_AUTOVACUUM");
        assert_eq!(WAL_FULLFSYNC_ENV, "SPG_WAL_FULLFSYNC");
        assert_eq!(FREEZER_DISABLE_ENV, "SPG_FREEZER_DISABLE");
        // v7.38.18 — the file that decides who may connect at all. It
        // is read at STARTUP rather than at the first connection, so a
        // malformed security file stops the server instead of failing
        // later on whoever happens to dial in.
        assert_eq!(super::HBA_FILE_ENV, "SPG_HBA_FILE");

        // Unset keeps each default, which is what every deployment that
        // sets nothing already has.
        assert!(autovacuum_enabled_from(None), "autovacuum is on by default");
        assert!(!wal_fullfsync_from(None), "the barrier sync is the default");
        assert!(!freezer_disabled_from(None), "the freezer runs by default");

        // And every spelling of off means off, in all four directions.
        for off in ["0", "off", "false", "no", "OFF"] {
            assert!(!autovacuum_enabled_from(Some(off)), "{off:?} turns it off");
            assert!(!wal_fullfsync_from(Some(off)), "{off:?}");
            assert!(!freezer_disabled_from(Some(off)), "{off:?}");
        }
        for on in ["1", "on", "true", "yes", "ON"] {
            assert!(autovacuum_enabled_from(Some(on)), "{on:?}");
            assert!(wal_fullfsync_from(Some(on)), "{on:?}");
            assert!(freezer_disabled_from(Some(on)), "{on:?}");
        }

        // The specific misreading these replaced. `SPG_FREEZER_DISABLE`
        // took every value but `0` as ON, so an operator writing
        // `=false` -- meaning DO NOT disable it -- disabled it.
        assert!(
            !freezer_disabled_from(Some("false")),
            "`=false` must not disable the freezer"
        );
        // Same shape on the sync knob, where the old reading erred
        // towards more durability rather than less.
        assert!(!wal_fullfsync_from(Some("false")));
    }

    /// `SPG_TEMP_DIR` decides which disk a spilling sort fills.
    ///
    /// The comment on `temp_dir` has said since round 787 that it is
    /// "kept as a function rather than a cached path so a test can point
    /// the variable somewhere else". This is that test, arriving late.
    #[test]
    fn the_temp_dir_switch_places_runs_where_it_says() {
        use super::tempstore::{TEMP_DIR_ENV, temp_dir_from};
        use std::path::PathBuf;

        assert_eq!(TEMP_DIR_ENV, "SPG_TEMP_DIR");

        assert_eq!(
            temp_dir_from(Some("/var/spg/spill".into())),
            PathBuf::from("/var/spg/spill")
        );
        // Unset falls back to the OS temp directory, which is where
        // every deployment that sets nothing already spills.
        assert_eq!(temp_dir_from(None), std::env::temp_dir());
        // A container exporting `SPG_TEMP_DIR=` must not place runs at
        // the empty path -- that is the root-relative current directory,
        // and a sort would spill into whatever the server was started
        // from.
        assert_eq!(temp_dir_from(Some("".into())), std::env::temp_dir());
    }
    /// v7.38.18 (G5) — one reading of a boolean switch, and the reading
    /// PostgreSQL's operators already know.
    ///
    /// SPG had two. `SPG_AUTOVACUUM` took `0`, `false` or `off` as off;
    /// four others took only `0`, so `false` meant ON. For the fsync
    /// knob that is the safe direction. For `SPG_FREEZER_DISABLE` it is
    /// not: an operator writing `=false`, meaning *do not disable it*,
    /// disabled it, and nothing said so.
    #[test]
    fn a_boolean_switch_reads_the_same_way_everywhere() {
        use super::env_bool;
        for off in ["0", "off", "false", "no", "OFF", "False", "  off  "] {
            assert_eq!(env_bool(Some(off)), Some(false), "{off:?} is off");
        }
        for on in ["1", "on", "true", "yes", "ON", "True", " yes "] {
            assert_eq!(env_bool(Some(on)), Some(true), "{on:?} is on");
        }
        // Unset, blank and unrecognised all answer "nothing was said",
        // so each caller keeps its own default instead of inheriting one
        // from here. A container exporting `SPG_AUTOVACUUM=` must not
        // read as a decision.
        assert_eq!(env_bool(None), None);
        assert_eq!(env_bool(Some("")), None);
        assert_eq!(env_bool(Some("   ")), None);
        assert_eq!(env_bool(Some("maybe")), None);
        // The specific misreading this replaced: `false` is OFF, not ON.
        assert_ne!(env_bool(Some("false")), Some(true));
    }
    /// v7.38.18 — the three PG-spelled env names are a promise, and
    /// nothing was checking it.
    ///
    /// `SPG_STATEMENT_TIMEOUT`, `SPG_AUTOVACUUM_NAPTIME` and
    /// `SPG_LOG_MIN_DURATION` exist so an operator migrating from
    /// PostgreSQL can write the name they already know. All three were
    /// listed as unexercised in `xtests/sigil/runtime-env.md`: no test,
    /// script or workflow named them outside a comment. A typo in either
    /// column of the ALIAS table would have meant a deployer setting
    /// `SPG_STATEMENT_TIMEOUT=50` got no timeout, and got no complaint
    /// either.
    ///
    /// This pins the MAPPING. That the resolved key then does something
    /// is a separate fact, held by `e2e_query_ns_budget.rs`, which
    /// spawns a server with `SPG_QUERY_TIMEOUT_MS` and watches a query
    /// die. The two together are the promise; neither alone is.
    #[test]
    fn the_pg_spelled_env_names_resolve_to_the_switches_they_promise() {
        use super::env_resolve_with;
        let only =
            |k: &'static str, v: &'static str| move |q: &str| (q == k).then(|| v.to_string());

        // Each PG name reaches the SPG switch it is documented to reach.
        assert_eq!(
            env_resolve_with("SPG_QUERY_TIMEOUT_MS", only("SPG_STATEMENT_TIMEOUT", "50")),
            Some("50".into())
        );
        assert_eq!(
            env_resolve_with(
                "SPG_AUTO_ANALYZE_INTERVAL_MS",
                only("SPG_AUTOVACUUM_NAPTIME", "60000")
            ),
            Some("60000".into())
        );
        assert_eq!(
            env_resolve_with(
                "SPG_SLOW_QUERY_THRESHOLD_MS",
                only("SPG_LOG_MIN_DURATION", "250")
            ),
            Some("250".into())
        );

        // ...and not some other switch. Without this the test would pass
        // on an alias table that mapped every PG name to one key.
        assert_eq!(
            env_resolve_with(
                "SPG_SLOW_QUERY_THRESHOLD_MS",
                only("SPG_STATEMENT_TIMEOUT", "50")
            ),
            None
        );

        // The PG spelling wins when both are set, which is the migration
        // direction the doc commits to.
        assert_eq!(
            env_resolve_with("SPG_QUERY_TIMEOUT_MS", |q: &str| match q {
                "SPG_STATEMENT_TIMEOUT" => Some("50".into()),
                "SPG_QUERY_TIMEOUT_MS" => Some("9999".into()),
                _ => None,
            }),
            Some("50".into())
        );

        // An empty PG-spelled value is not a value: it falls through
        // rather than overriding the SPG-spelled one with nothing.
        assert_eq!(
            env_resolve_with("SPG_QUERY_TIMEOUT_MS", |q: &str| match q {
                "SPG_STATEMENT_TIMEOUT" => Some(String::new()),
                "SPG_QUERY_TIMEOUT_MS" => Some("9999".into()),
                _ => None,
            }),
            Some("9999".into())
        );

        // A switch with no alias still reads itself, and an unset one is
        // still None.
        assert_eq!(
            env_resolve_with("SPG_ADDR", only("SPG_ADDR", "127.0.0.1:0")),
            Some("127.0.0.1:0".into())
        );
        assert_eq!(env_resolve_with("SPG_ADDR", |_: &str| None), None);
    }

    /// r1017 — the OTHER slow-query knob, and the one that had no off
    /// switch at all.
    ///
    /// `SPG_SLOW_QUERY_THRESHOLD_MS` drives the engine's `slow_query`
    /// event; `SPG_SLOW_QUERY_LOG_MS` above drives the server log. Their
    /// zeroes do NOT mean the same thing, which is why they get separate
    /// pins: this one rides PG's `log_min_duration_statement` scale, where
    /// zero reports every statement and the off switch is `-1`.
    ///
    /// Found by auditing every knob the tunables table documents a zero
    /// for, after the two zero-dropping bugs above. The table said this
    /// one defaulted to `0` (off); it has always defaulted to 100 ms, and
    /// the old `u64` parse meant a `-1` written by an operator reading
    /// across from PG landed on that same 100 ms — the log stayed on, and
    /// nothing reported that the value had been rejected.
    #[test]
    fn the_slow_query_event_threshold_rides_pgs_scale() {
        use super::slow_query_threshold_us_from_raw;
        let us = |raw: Option<&str>| slow_query_threshold_us_from_raw(raw.map(str::to_string));

        assert_eq!(us(Some("-1")), None, "PG's -1 turns the log off");
        assert_eq!(us(Some("-250")), None, "any negative is off, as in PG");
        assert_eq!(
            us(Some("0")),
            Some(0),
            "zero reports every statement — it is NOT the off switch here"
        );
        assert_eq!(us(Some("250")), Some(250_000), "a floor arrives in µs");
        assert_eq!(us(None), Some(100_000), "unset is the 100 ms default");
        assert_eq!(us(Some("junk")), Some(100_000), "so is an unreadable value");
        // The floor is operator-supplied, so the ms→µs conversion has to
        // hold at the top of the range rather than wrap into a tiny one.
        assert_eq!(us(Some(&i64::MAX.to_string())), Some(u64::MAX));
    }
}

/// v7.37.25 (25.5) — PG GUC name alignment.
///
/// Maps the SPG-spelled env var key to the PG-spelled alias every
/// env reader honours transparently. When both are set the PG-spelled
/// alias wins (the migration target the doc commitment promised);
/// when neither is set returns None — both env vars unset is the
/// same as today.
///
/// Adding a new pair is one line below; the readers (`parse_env_u64`
/// / `parse_env_usize` + any future `_string` variant) inherit
/// resolution automatically.
fn env_resolve(env_key: &str) -> Option<String> {
    env_resolve_with(env_key, |k| env::var(k).ok())
}

/// v7.38.18 — the mapping, separated from the environment so it can be
/// tested without mutating a process-global.
///
/// These three names are a promise to an operator migrating from
/// PostgreSQL, and until now nothing in this repository named them
/// outside a comment: the runtime-switch register listed all three as
/// unexercised. A typo on either side of the table would have meant a
/// deployer setting `SPG_STATEMENT_TIMEOUT` got no timeout at all, with
/// nothing to say so.
fn env_resolve_with(env_key: &str, get: impl Fn(&str) -> Option<String>) -> Option<String> {
    // PG-spelled alias → SPG-spelled current key. PG-spelled wins
    // when set on the assumption that an operator who wrote the
    // PG-style name was doing so deliberately.
    const ALIASES: &[(&str, &str)] = &[
        // SPG_STATEMENT_TIMEOUT mirrors PG's statement_timeout GUC,
        // expressed in ms here (PG accepts unit suffixes; SPG keeps
        // its existing bare-integer-ms surface — coercion ships in
        // a follow-up if a customer needs unit-suffix parsing).
        ("SPG_STATEMENT_TIMEOUT", "SPG_QUERY_TIMEOUT_MS"),
        // PG's autovacuum_naptime is in seconds; SPG's surface is
        // ms. PG operators converting will write a milliseconds
        // value here, matching the existing semantics; the GUC name
        // just makes the per-database scrape script obvious.
        ("SPG_AUTOVACUUM_NAPTIME", "SPG_AUTO_ANALYZE_INTERVAL_MS"),
        // PG's log_min_duration_statement is the ms threshold below
        // which queries are not logged. SPG's existing name spells
        // the same semantics with a different label.
        ("SPG_LOG_MIN_DURATION", "SPG_SLOW_QUERY_THRESHOLD_MS"),
    ];
    // Prefer the PG-spelled alias when its mapping owns this key.
    for (pg_name, spg_name) in ALIASES {
        if *spg_name == env_key
            && let Some(v) = get(pg_name)
            && !v.is_empty()
        {
            return Some(v);
        }
    }
    get(env_key)
}

/// v5.1: parse `SPG_PRELOAD_COLD_SEGMENT` into a list of
/// `(table, index, path)` specs. Format is a `;`-separated list
/// of `table:index:path` triples — e.g.
/// `users:by_id:/tmp/users.spg;orders:by_oid:/tmp/orders.spg`.
/// Malformed entries are logged and skipped; a fully empty / unset
/// env yields an empty Vec and the dispatch hot path stays no-op.
fn parse_cold_preload_env() -> Vec<ColdPreloadSpec> {
    let Ok(raw) = env::var("SPG_PRELOAD_COLD_SEGMENT") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in raw.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let parts: Vec<&str> = entry.splitn(3, ':').collect();
        if parts.len() != 3 {
            eprintln!(
                "spg-server: SPG_PRELOAD_COLD_SEGMENT entry {entry:?} \
                 ignored — expected `table:index:path`"
            );
            continue;
        }
        let table = parts[0].trim().to_string();
        let index = parts[1].trim().to_string();
        let path = PathBuf::from(parts[2].trim());
        if table.is_empty() || index.is_empty() || path.as_os_str().is_empty() {
            eprintln!(
                "spg-server: SPG_PRELOAD_COLD_SEGMENT entry {entry:?} \
                 ignored — empty table / index / path"
            );
            continue;
        }
        out.push(ColdPreloadSpec {
            table,
            index,
            path,
            loaded: AtomicBool::new(false),
        });
    }
    if !out.is_empty() {
        eprintln!(
            "spg-server: cold-tier preload queue has {} spec(s); each one \
             will load on the first Op::Query after its table + index \
             both exist",
            out.len()
        );
    }
    out
}

/// v5.1: lazy cold-tier preload. Walks the spec queue; for each
/// unloaded spec where the target table + index both already
/// exist in the catalog, reads the segment bytes, registers the
/// segment via `Catalog::load_segment_bytes`, and wires every PK
/// in the segment as a `RowLocator::Cold` on the named index.
///
/// Short-circuits via `cold_preload_done` once every spec is
/// loaded so the dispatch hot path drops to one Relaxed load.
/// Errors don't fail the calling query — they're logged on
/// stderr and the spec stays pending for retry.
#[allow(
    clippy::too_many_lines,
    reason = "single-purpose preload routine; splitting hurts readability more than the line count helps"
)]
/// v6.1.4 — reconcile subscriber workers to the engine catalog.
/// Idempotent + cheap when nothing changed. Called at startup and
/// after any auto-commit that flipped `modified_catalog: true`.
///
/// Algorithm:
///   1. Snapshot wanted-state from `engine.subscriptions()`.
///   2. Workers in registry but not in catalog → flag shutdown +
///      drop the row.
///   3. Workers in catalog but not in registry → spawn a thread.
///
/// The registry is a `Mutex<BTreeMap<name, Arc<AtomicBool>>>`; the
/// flag is shared with the worker so signalling is lock-free.
/// v6.1.6 — read `<base>.cluster_id` (8 bytes LE) or, if absent,
/// generate a fresh random `u64` and persist it. The sidecar lives
/// alongside the WAL (or db file when no WAL is configured) so a
/// follower restart picks up the same `cluster_id` and cycle
/// detection survives across the bounce. Servers running with no
/// db_path AND no wal_path get an in-memory only `cluster_id` —
/// uniqueness is per-process, fine for ephemeral test workloads.
fn cluster_id_sidecar_path(wal_path: Option<&Path>, db_path: Option<&Path>) -> Option<PathBuf> {
    let base = wal_path.or(db_path)?;
    let mut name = base
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
        .unwrap_or_default();
    name.push(".cluster_id");
    Some(base.with_file_name(name))
}

/// v7.39.4 — `<base>.collation`, the same sidecar shape as
/// `.cluster_id`, and it exists because a collation was not durable.
///
/// A database's collation lives in the catalog, and a catalog is only
/// on disk after a checkpoint. Every crash and every plain `kill`
/// therefore starts from an EMPTY catalog and rebuilds from the WAL —
/// with no collation in it. `apply_database_collation` runs after
/// replay (v7.38.19, deliberately, so an environment variable cannot
/// change a database that already has one), sees a catalog full of
/// replayed tables and no collation, and refuses. The database comes
/// back ordering by BYTES.
///
/// Measured on the published 7.39.3 image, same container, same
/// `SPG_LC_COLLATE=en_US.utf8`, same table, same query:
///
/// ```text
/// before restart   a,A,b,B      the collator's order
/// after restart    A,B,a,b      byte order
/// startup line     database collation "C"
/// ```
///
/// The v7.38.19 guard is right and stays: what was missing is anything
/// durable for it to consult. This file is that. It is written when a
/// collation is first established and read BEFORE replay, so the
/// catalog carries the database's own collation into recovery and the
/// guard then compares like with like.
fn collation_sidecar_path(wal_path: Option<&Path>, db_path: Option<&Path>) -> Option<PathBuf> {
    let base = wal_path.or(db_path)?;
    let mut name = base
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
        .unwrap_or_default();
    name.push(".collation");
    Some(base.with_file_name(name))
}

/// The collation this database was created with, if it recorded one.
fn read_collation_sidecar(wal_path: Option<&Path>, db_path: Option<&Path>) -> Option<String> {
    let p = collation_sidecar_path(wal_path, db_path)?;
    let text = std::fs::read_to_string(&p).ok()?;
    let name = text.trim();
    if name.is_empty() {
        return None;
    }
    Some(name.to_string())
}

/// Record it, once. A write that fails is reported and not fatal: the
/// server still serves, and the next restart is the one that suffers,
/// which is exactly what the message says.
fn write_collation_sidecar(wal_path: Option<&Path>, db_path: Option<&Path>, name: &str) {
    let Some(p) = collation_sidecar_path(wal_path, db_path) else {
        return;
    };
    if p.exists() {
        return;
    }
    if let Err(e) = std::fs::write(&p, name) {
        eprintln!(
            "spg-server: collation sidecar write to {} failed: {e} — \
             this database will come back ordering by bytes if it is \
             restarted before a checkpoint",
            p.display()
        );
    }
}

fn load_or_generate_cluster_id(wal_path: Option<&Path>, db_path: Option<&Path>) -> u64 {
    if let Some(p) = cluster_id_sidecar_path(wal_path, db_path) {
        if p.exists()
            && let Ok(bytes) = std::fs::read(&p)
            && bytes.len() == 8
        {
            return u64::from_le_bytes(bytes.try_into().unwrap());
        }
        let id = generate_cluster_id();
        if let Err(e) = std::fs::write(&p, id.to_le_bytes()) {
            eprintln!(
                "spg-server: cluster_id sidecar write to {} failed: {e} — \
                 keeping in-memory id (cycle detection won't survive restart)",
                p.display()
            );
        }
        id
    } else {
        generate_cluster_id()
    }
}

/// Cheap non-crypto u64 mixing PID + wall-clock nanos. Good enough
/// for distinguishing 1000-server topologies; not a security
/// surface (no auth tokens derived from it). Lives entirely in
/// the host process.
fn generate_cluster_id() -> u64 {
    let pid = u64::from(std::process::id());
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
    // SplitMix64-shaped finaliser — spreads PID + time bits across
    // all 64 output bits.
    let mut x = ts.wrapping_mul(6364136223846793005).wrapping_add(pid);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

/// v6.2.1 — interval (milliseconds) between auto-analyze sweeps.
/// Defaults to 30 s. Tests set `SPG_AUTO_ANALYZE_INTERVAL_MS=200`
/// so the sweep fires within their probe window.
pub(crate) fn auto_analyze_interval_ms() -> u64 {
    // v7.37.25 (25.5) — honours `SPG_AUTOVACUUM_NAPTIME` (PG-aligned
    // alias) ahead of the legacy `SPG_AUTO_ANALYZE_INTERVAL_MS`.
    env_resolve("SPG_AUTO_ANALYZE_INTERVAL_MS")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(30_000)
}

/// v6.2.1 — spawn the background auto-analyze worker. One thread
/// per server. Sleeps in small ticks (200 ms) so the worker can
/// check for shutdown promptly even mid-interval.
pub(crate) fn spawn_auto_analyze_worker(state: Arc<ServerState>) {
    let interval = std::time::Duration::from_millis(auto_analyze_interval_ms());
    if interval.is_zero() {
        // Opt-out — interval 0 disables the worker entirely.
        return;
    }
    thread::Builder::new()
        .name("spg-auto-analyze".into())
        .spawn(move || {
            run_auto_analyze_loop(state, interval);
        })
        .ok();
}

const AUTO_ANALYZE_TICK: std::time::Duration = std::time::Duration::from_millis(200);

fn run_auto_analyze_loop(state: Arc<ServerState>, interval: std::time::Duration) {
    let mut last_sweep = std::time::Instant::now();
    loop {
        // Bounded sleep so a future shutdown signal (or
        // SIGTERM-driven exit) doesn't wait the full interval.
        thread::sleep(AUTO_ANALYZE_TICK);
        if last_sweep.elapsed() < interval {
            continue;
        }
        last_sweep = std::time::Instant::now();
        // Phase 1: snapshot the work-list under the read lock.
        let needs: Vec<String> = {
            let Ok(eng) = state.engine.read() else {
                continue;
            };
            eng.tables_needing_analyze()
        };
        if needs.is_empty() {
            continue;
        }
        // Phase 2: take the write lock once per table. Holding
        // briefly is critical — ANALYZE itself is fast on small
        // tables (sub-ms) and bounded on larger ones. A long
        // write-lock would block every other query.
        for table in &needs {
            let Ok(mut eng) = state.engine.write() else {
                break;
            };
            // The catalog may have changed since the read-lock
            // released (DROP TABLE, etc.) — re-check before
            // ANALYZE so we don't error-out a clean sweep.
            if eng.catalog().get(table).is_none() {
                continue;
            }
            if let Err(e) = eng.execute(&format!("ANALYZE {}", quote_ident_simple(table))) {
                eprintln!("spg-server: auto-analyze {table:?} failed: {e}");
            }
        }
    }
}

/// v6.2.1 — tiny SQL-ident quoter used by the auto-analyze worker
/// when composing `ANALYZE <name>`. Mirrors `spg_sql::ast::
/// quote_ident` behaviour but lives in the server crate so we
/// don't add a new spg-sql dependency just for one helper.
fn quote_ident_simple(name: &str) -> String {
    let needs_quote = name.is_empty()
        || name
            .chars()
            .any(|c| !(c.is_ascii_alphanumeric() || c == '_'))
        || name.starts_with(|c: char| c.is_ascii_digit());
    if needs_quote {
        let escaped: String = name
            .chars()
            .flat_map(|c| if c == '"' { vec!['"', '"'] } else { vec![c] })
            .collect();
        format!("\"{escaped}\"")
    } else {
        name.to_string()
    }
}

pub(crate) fn reconcile_subscriptions(state: &Arc<ServerState>) {
    use std::collections::BTreeMap;
    let want: BTreeMap<String, (String, bool, u64, Vec<String>)> = {
        let Ok(eng) = state.engine.read() else {
            return;
        };
        eng.subscriptions()
            .iter()
            .map(|(n, s)| {
                (
                    n.clone(),
                    (
                        s.conn_str.clone(),
                        s.enabled,
                        s.last_received_pos,
                        s.publications.clone(),
                    ),
                )
            })
            .collect()
    };
    let Ok(mut workers) = state.sub_workers.lock() else {
        return;
    };
    // Step 1: tear down workers that are no longer wanted.
    let stale: Vec<String> = workers
        .keys()
        .filter(|n| !want.contains_key(n.as_str()))
        .cloned()
        .collect();
    for name in stale {
        if let Some(flag) = workers.remove(&name) {
            flag.store(true, std::sync::atomic::Ordering::Release);
        }
    }
    // Step 2: spawn workers for newly enabled subscriptions.
    for (name, (conn_str, enabled, pos, publications)) in &want {
        if !enabled {
            continue;
        }
        if workers.contains_key(name) {
            continue;
        }
        // 9.2.0 — a subscription that has never streamed starts where its
        // publisher is now, before the statement that created it is
        // answered. It started where the publisher was when its worker
        // first connected, so rows written right after CREATE SUBSCRIPTION
        // returned were never sent.
        if *pos == 0 {
            replication::fix_subscription_start(state, name, conn_str, publications);
        }
        let flag = Arc::new(AtomicBool::new(false));
        let flag_for_worker = Arc::clone(&flag);
        let state_for_worker = Arc::clone(state);
        let name_clone = name.clone();
        let conn_clone = conn_str.clone();
        let thread_name = format!("spg-sub-{}", name.chars().take(20).collect::<String>());
        thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                replication::run_subscription_worker(
                    name_clone,
                    conn_clone,
                    state_for_worker,
                    flag_for_worker,
                );
            })
            .ok();
        workers.insert(name.clone(), flag);
    }
}

pub(crate) fn try_lazy_preload_cold(state: &ServerState) {
    if state.cold_preload_done.load(Ordering::Relaxed) {
        return;
    }
    let mut still_pending = 0usize;
    for spec in &state.cold_preload {
        if spec.loaded.load(Ordering::Relaxed) {
            continue;
        }
        // Quick read-only probe: does (table, index) exist yet?
        let ready = {
            let Ok(engine) = state.engine.read() else {
                return;
            };
            let cat = engine.catalog();
            cat.get(&spec.table)
                .is_some_and(|t| t.indices().iter().any(|i| i.name == spec.index))
        };
        if !ready {
            still_pending += 1;
            continue;
        }
        let bytes = match std::fs::read(&spec.path) {
            Ok(b) => b,
            Err(e) => {
                eprintln!(
                    "spg-server: cold preload {}:{} from {} failed: {e}; \
                     marking loaded to avoid retry storm",
                    spec.table,
                    spec.index,
                    spec.path.display()
                );
                spec.loaded.store(true, Ordering::Relaxed);
                continue;
            }
        };
        let Ok(mut engine) = state.engine.write() else {
            return;
        };
        // Snapshot the catalog, register the segment, enumerate
        // its keys, and reinstall under one write lock so a
        // concurrent reader can't observe a partially-wired index.
        let mut cat = engine.catalog().clone();
        let seg_id = match cat.load_segment_bytes(bytes) {
            Ok(id) => id,
            Err(e) => {
                eprintln!(
                    "spg-server: cold preload {}:{} parse failed: {e}",
                    spec.table, spec.index
                );
                spec.loaded.store(true, Ordering::Relaxed);
                continue;
            }
        };
        let pairs: Vec<(spg_storage::IndexKey, spg_storage::RowLocator)> = {
            let Some(seg) = cat.cold_segment(seg_id) else {
                eprintln!(
                    "spg-server: cold preload {}:{} segment_id {seg_id} \
                     vanished after load — should be impossible",
                    spec.table, spec.index
                );
                spec.loaded.store(true, Ordering::Relaxed);
                continue;
            };
            seg.scan()
                .map(|(key, _payload)| {
                    (
                        spg_storage::IndexKey::Int(
                            i64::try_from(key).expect("cold-segment PK fits in i64"),
                        ),
                        spg_storage::RowLocator::Cold {
                            segment_id: seg_id,
                            page_offset: 0,
                        },
                    )
                })
                .collect()
        };
        let pairs_count = pairs.len();
        let Some(table_mut) = cat.get_mut(&spec.table) else {
            eprintln!(
                "spg-server: cold preload {}:{} table disappeared mid-load",
                spec.table, spec.index
            );
            spec.loaded.store(true, Ordering::Relaxed);
            continue;
        };
        if let Err(e) = table_mut.register_cold_locators(&spec.index, pairs) {
            eprintln!(
                "spg-server: cold preload {}:{} register_cold_locators failed: {e}",
                spec.table, spec.index
            );
            spec.loaded.store(true, Ordering::Relaxed);
            continue;
        }
        engine.replace_catalog(cat);
        spec.loaded.store(true, Ordering::Relaxed);
        // v5.3.1: record the segment_id → path mapping so a future
        // CHECKPOINT can emit it into the manifest. Best-effort:
        // mutex poisoning is logged and the loop continues —
        // legacy `SPG_PRELOAD_COLD_SEGMENT` still works without it.
        if let Ok(mut paths) = state.cold_segment_paths.lock() {
            paths.insert(seg_id, spec.path.clone());
        }
        eprintln!(
            "spg-server: cold preload {}:{} loaded {} row(s) from {}",
            spec.table,
            spec.index,
            pairs_count,
            spec.path.display()
        );
    }
    if still_pending == 0 {
        state.cold_preload_done.store(true, Ordering::Relaxed);
    }
}

#[allow(clippy::too_many_lines)] // startup wires snapshot+audit+WAL+bootstrap; splitting scatters init logic
fn run(
    addr: &str,
    db_path: Option<PathBuf>,
    audit_path: Option<PathBuf>,
    wal_path: Option<PathBuf>,
    password: Option<String>,
    limits: Limits,
    boot_gucs: Vec<(String, String)>,
) -> std::io::Result<()> {
    // v5.3.1: pre-allocated path map so the manifest reader can
    // populate it before ServerState is built. After `run` finishes
    // setup it gets moved into `ServerState::cold_segment_paths`.
    let mut cold_segment_paths: BTreeMap<u32, PathBuf> = BTreeMap::new();
    let (base_engine, manifest_wal_baseline) =
        restore_engine(db_path.as_deref(), &mut cold_segment_paths)?;
    // r1058 — the server host reads the test-mode GUC snapshot too.
    // Found by the perm-runner's wire permutations: every SPG_TEST_*
    // knob was embedded-only before this line, so the server legs
    // could not pin nondeterminism (clock, seed, plan gates).
    // `with_env_cfg` comes AFTER `with_clock` so a fixed test clock
    // overrides the wall clock. Production default is a no-op.
    let mut engine = base_engine
        .with_clock(wall_clock_micros)
        .with_salt_fn(urandom_salt_or_panic)
        .with_env_cfg(spg_engine::testkit::EnvConfig::from_env());

    if let Some(n) = limits.max_query_rows {
        engine = engine.with_max_query_rows(n);
    }

    // v7.30.3 (mailrs round-26) — wire the same SPG_MAX_QUERY_BYTES
    // value into the engine's approximate join-materialisation
    // budget. The allocator-level budget above (`alloc_budget`)
    // stays the precise outer layer; the engine-level meter errors
    // with the actionable QueryBytesExceeded message before the
    // allocator has to trip the cancel flag.
    let engine_byte_cap: Option<usize> = match limits.max_query_bytes {
        Some(0) => None,
        Some(n) => usize::try_from(n).ok(),
        None => usize::try_from(DEFAULT_MAX_QUERY_BYTES).ok(),
    };
    if let Some(n) = engine_byte_cap {
        engine = engine.with_max_query_bytes(n);
    }

    // v7.37.16 — the in-place MVCC write path defaults ON; the env is a
    // two-way override (`SPG_MVCC_INPLACE=0|false|off` reverts to the
    // legacy physical delete). Survives the provider-rebuild swap below
    // (the flag rides the moved engine).
    match std::env::var("SPG_MVCC_INPLACE").ok().as_deref() {
        Some(v) if v == "0" || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("off") => {
            engine.set_mvcc_inplace(false);
        }
        Some(v) if v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("on") => {
            engine.set_mvcc_inplace(true);
        }
        _ => {}
    }
    // v7.37.16 — autovacuum defaults ON; `SPG_AUTOVACUUM=0|false|off`
    // disables (operators running their own vacuum cadence).
    //
    // v7.39 (round 173) — on the server, autovacuum runs in a
    // background worker (PG's shape), never inside a client
    // statement: the inline statement-exit trigger is switched off
    // here and the worker (spawned after ServerState is built, same
    // predicate) drives `autovacuum_tick` on its naptime cadence.
    // The two must move together — inline-off without the worker
    // would let dead rows grow without bound.
    // v7.38.18 (G5) — through the one reader; unset stays on.
    let autovacuum_enabled = autovacuum_enabled_from(env::var(AUTOVACUUM_ENV).ok().as_deref());
    if autovacuum_enabled {
        engine.set_autovacuum_inline(false);
    } else {
        engine.set_autovacuum(false);
    }
    // v7.39 — parallel aggregation defaults ON on the server (the
    // no_std engine can't spawn threads; we inject the executor).
    // `SPG_PARALLEL=0|false|off` reverts to single-threaded scans.
    if !std::env::var("SPG_PARALLEL")
        .is_ok_and(|v| v == "0" || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("off"))
    {
        engine.set_parallel_runner(std::sync::Arc::new(ScopedThreadRunner));
    }
    // v7.39 (pg_stat knife A) — pg_stat_database.numbackends reads the
    // live connection count.
    engine.set_backend_count_fn(live_backend_count);
    engine.set_backend_pid_fn(current_backend_pid);
    engine.set_backend_signal_fn(signal_backend);
    // v7.39 (round 786, T35 Phase A) — spill storage. Sweep any runs a
    // previous process was killed before dropping, then hand the engine
    // its factory. Phase B is what starts using it; installing it here
    // changes no behaviour on its own.
    let swept = tempstore::sweep_orphans(&tempstore::temp_dir());
    if swept > 0 {
        eprintln!("spg-server: swept {swept} orphaned sort-spill file(s)");
    }
    engine.set_temp_run_factory(tempstore::create_run);
    // v7.39 (tz epic) — named-timezone lookups via the system zoneinfo.
    engine.set_tz_fns(
        spg_tzif::tz_offset_at,
        spg_tzif::tz_local_to_utc,
        spg_tzif::tz_canonical,
        spg_tzif::tz_abbrev_at,
    );
    // v7.39 (round 502) — and the enumerator behind pg_timezone_names.
    engine.set_tz_all_fn(spg_tzif::tz_all_at);

    let audit_log = match &audit_path {
        Some(p) if p.exists() => {
            let bytes = fs::read(p)?;
            let log = AuditLog::deserialize(&bytes).map_err(|e| {
                std::io::Error::other(format!("audit log {} rejected: {e}", p.display()))
            })?;
            eprintln!(
                "spg-server: verified audit log {} ({} entries)",
                p.display(),
                log.len()
            );
            log
        }
        Some(p) => {
            // Write a fresh header so the first append has somewhere to go.
            fs::write(p, AuditLog::header_bytes())?;
            eprintln!("spg-server: started fresh audit log at {}", p.display());
            AuditLog::new()
        }
        None => AuditLog::new(),
    };

    // v7.39.4 — the database's OWN collation, before replay puts tables
    // in the catalog and the guard below has nothing left to compare.
    //
    // `declare_db_collation` and not `set_db_collation`: this is not a
    // request from the environment, it is what this database recorded
    // about itself, and it is installed while the catalog is still
    // empty. If the sidecar is absent (a database from before this
    // version, or one that never had a collation) nothing happens and
    // the old behaviour stands.
    if let Some(recorded) = read_collation_sidecar(wal_path.as_deref(), db_path.as_deref()) {
        match engine.declare_database_collation(&recorded) {
            Ok(true) => {}
            Ok(false) | Err(_) => eprintln!(
                "spg-server: the recorded collation {recorded:?} could not be \
                 installed before replay — this start orders by bytes"
            ),
        }
    }

    let Recovered {
        follower_replay,
        folded_to,
        baseline_past_end,
    } = replay_wal_into_engine(&mut engine, wal_path.as_deref(), manifest_wal_baseline)?;
    // 9.2.0 — a checkpoint stopped after starting a new WAL file: the
    // manifest still names a baseline in the old one. It pairs the
    // snapshot on disk with the new file from its start, which is what
    // was just replayed; say so before the file grows past the old
    // number and recovery would skip records.
    if baseline_past_end && let Some(db) = db_path.as_deref() {
        let snapshot = fs::read(db)?;
        try_write_manifest(db, &snapshot, &cold_segment_paths, 0)?;
    }

    // v7.38.19 — AFTER replay, and the ordering is the whole guard.
    //
    // `set_db_collation` refuses to change a collation once the
    // database has tables, because every index key was built under the
    // old one. That guard is only as good as what the catalog holds
    // when it runs, and this used to run before the WAL was replayed.
    //
    // A server killed without checkpointing -- which is every crash and
    // every plain `kill` -- starts from an EMPTY catalog and rebuilds
    // itself from the WAL. Measured: a database created under `C`
    // holding `apple, Bob, Zebra`, restarted from the same directory
    // with `SPG_LC_COLLATE=en_US.utf8`, came back declaring
    // `en_US.utf8` and answering `apple, Bob, Zebra` where it had
    // answered `Bob, Zebra, apple`. Every text sort in the database
    // silently changed answer because an environment variable did.
    //
    // PostgreSQL cannot do this: `initdb` writes the collation into the
    // cluster and a later `LANG` does not touch it. Running after
    // replay is what makes SPG's guard mean the same thing.
    apply_database_collation(&mut engine);

    // v7.39.4 — and record whatever is now in force, so the next start
    // does not have to ask the environment. Written once; a database
    // that already has the file keeps it.
    // `C` is the default and needs no file: a database with no sidecar
    // reads back as `C` already, and writing one would only add a way
    // for the two to disagree.
    let effective = engine.database_collation().to_string();
    if !effective.eq_ignore_ascii_case("C") {
        write_collation_sidecar(wal_path.as_deref(), db_path.as_deref(), &effective);
    }

    bootstrap_admin_from_env(
        &mut engine,
        db_path.as_deref(),
        folded_to,
        &cold_segment_paths,
    )?;

    // v7.40.11 — validate the `-c` settings by APPLYING them, which is
    // the same rule `SET` uses rather than a second list that could
    // drift from it. A name the server does not know stops the boot and
    // says which one: accepting a setting and discarding it is the
    // worst of the three available behaviours, and that is exactly what
    // the startup packet was doing (sentori §3.13).
    // 8.0.2 — as an AST, for the reason the startup-packet path in
    // `pgwire.rs` says at length: a value pasted into a `SET` and
    // reparsed is a value that can carry a quote, a semicolon or a
    // newline. `-c client_encoding='utf-8'` is the same shape asyncpg
    // sends, and it broke the same way. One construction, both
    // channels.
    for (k, v) in &boot_gucs {
        let stmt = spg_sql::ast::Statement::SetParameter {
            name: k.clone(),
            value: spg_sql::ast::SetValue::String(v.clone()),
            local: false,
        };
        if let Err(e) = engine.execute_prepared(stmt, &[]) {
            eprintln!("spg-server: fatal: -c {k}={v}: {e}");
            std::process::exit(1);
        }
    }

    let (wal, wal_sync_clone) = open_wal_for_append(wal_path.as_deref())?;
    // Recovery read what was on disk: durable up to the end.
    let wal_len_at_boot = match wal.as_ref() {
        Some(w) => w
            .lock()
            .map_err(|_| std::io::Error::other("wal mutex poisoned"))?
            .end_lsn(),
        None => 0,
    };

    let auth_msg = if password.is_some() {
        " (AUTH required)"
    } else {
        ""
    };
    let chaos = ChaosKnobs {
        wal_quota_bytes: parse_env_u64("SPG_FAIL_WAL_QUOTA_BYTES"),
        disable_wal_preflight: env::var("SPG_DISABLE_WAL_PREFLIGHT")
            .is_ok_and(|s| !s.is_empty() && s != "0"),
        fail_fsync_at: parse_env_u64("SPG_FAIL_FSYNC_AT"),
        fsync_delay_us: parse_env_u64("SPG_CHAOS_FSYNC_DELAY_US"),
        checkpoint_exit_after: parse_env_u64("SPG_CHAOS_CHECKPOINT_EXIT_AFTER"),
    };
    let cold_preload = parse_cold_preload_env();
    let cold_preload_done = AtomicBool::new(cold_preload.is_empty());
    let hot_tier_byte_budget =
        parse_env_u64("SPG_HOT_TIER_BYTES").unwrap_or(DEFAULT_HOT_TIER_BYTES);
    let cluster_id = load_or_generate_cluster_id(wal_path.as_deref(), db_path.as_deref());
    let state = Arc::new(ServerState {
        boot_gucs,
        engine: RwLock::new(engine),
        db_path,
        audit_log: Mutex::new(audit_log),
        audit_path,
        wal,
        wal_run_started: AtomicBool::new(false),
        wal_sessions_here: Mutex::new(std::collections::BTreeSet::new()),
        wal_generation: std::sync::atomic::AtomicU64::new(0),
        wal_durable: Mutex::new(wal_len_at_boot),
        wal_poisoned: AtomicBool::new(false),
        wal_cut_from: std::sync::atomic::AtomicU64::new(0),
        follower_replay: Mutex::new(follower_replay),
        wal_sync_clone: RwLock::new(wal_sync_clone),
        wal_path,
        commit_queue: Mutex::new(CommitQueueState {
            pending: VecDeque::new(),
            leader_active: false,
        }),
        password,
        limits,
        active_connections: AtomicUsize::new(0),
        metrics: Arc::new(observability::Metrics::default()),
        chaos,
        lag_state: Arc::new(replication::LagState::default()),
        cold_preload,
        cold_preload_done,
        hot_tier_byte_budget,
        cold_segment_paths: Mutex::new(cold_segment_paths),
        sub_workers: Mutex::new(BTreeMap::new()),
        cluster_id,
        wal_level: AtomicU8::new(parse_wal_level_env()),
        connections: RwLock::new(Vec::new()),
        async_commit_dirty: AtomicBool::new(false),
    });
    // v6.5.2 — register the global handle so the engine's
    // activity_provider callback can read the live registry. Safe
    // to set unconditionally: ACTIVITY_STATE is a OnceLock with
    // single-set semantics; subsequent server boots in the same
    // process (only relevant for tests) silently keep the first
    // state — engine refs through the static are always live.
    let _ = ACTIVITY_STATE.set(Arc::clone(&state));
    // v6.7.6 — drain the boot-time prefetch hit count into the
    // live metrics (the counter ran before ServerState existed).
    PREFETCH_HITS_BOOT.with(|cell| {
        let hits = cell.take();
        if hits > 0 {
            state
                .metrics
                .cold_prefetch_hits
                .store(hits, std::sync::atomic::Ordering::Relaxed);
        }
    });
    if let Ok(mut e) = state.engine.write() {
        // Replace the engine with one carrying the providers. The
        // builders consume by value, but we can swap in place by
        // taking ownership through std::mem::replace.
        let prev = std::mem::replace(&mut *e, Engine::new());
        // v6.5.6 — slow-query log threshold from env, default 100ms.
        // v7.37.25 (25.5) — honours `SPG_LOG_MIN_DURATION` (PG-aligned
        // alias) ahead of the legacy `SPG_SLOW_QUERY_THRESHOLD_MS`.
        // v7.37.16 — the value rides PG's `log_min_duration_statement`
        // scale, negatives included; see `slow_query_threshold_us_from_raw`.
        let wired = prev
            .with_activity_provider(activity_snapshot)
            .with_audit_providers(audit_chain_snapshot, audit_verify_snapshot);
        // 9.0.4 — the destination is installed either way. Off at boot
        // used to mean the callback was not there at all, so
        // `SET log_min_duration_statement = 1` had nothing to reach.
        *e = match slow_query_threshold_us_from_raw(env_resolve("SPG_SLOW_QUERY_THRESHOLD_MS")) {
            Some(slow_us) => wired.with_slow_query_log(slow_us, log_slow_query),
            None => wired.with_slow_query_logger(log_slow_query),
        };
        // v7.39 (round 476) — `pg_current_wal_lsn()` reports the WAL's real
        // byte position. Only when a WAL exists: without one, 0/0 is the
        // truth rather than a stub.
        if state.wal.is_some()
            && let Some(p) = state.wal_path.clone()
        {
            let _ = wal::WAL_PATH.set(p);
            e.set_wal_lsn_fn(wal::wal_lsn_position);
        }
        // v6.5.6 — operator-tunable plan cache cap.
        if let Ok(s) = std::env::var("SPG_PLAN_CACHE_MAX")
            && let Ok(n) = s.parse::<usize>()
        {
            e.set_plan_cache_max(n);
        }
    }

    // v6.1.4: spawn subscriber threads for any subscriptions
    // restored from the v4 snapshot envelope. Idempotent — if no
    // subscriptions exist (the common case), the call is a no-op.
    reconcile_subscriptions(&state);

    // v6.2.1: spawn the background auto-analyze worker. Single
    // thread per server — wakes every SPG_AUTO_ANALYZE_INTERVAL_MS
    // (default 30 s), reads the engine's `tables_needing_analyze()`
    // under a read-lock, then takes a write-lock per table to run
    // ANALYZE. The Acquire-load on the global shutdown atomic lets
    // the worker exit at server shutdown.
    spawn_auto_analyze_worker(Arc::clone(&state));

    let listener = TcpListener::bind(addr)?;
    let local = listener.local_addr()?;
    eprintln!("spg-server: listening on {local}{auth_msg}");
    // After replay, so it is the collation this server will actually
    // serve rather than the one it was told about at startup.
    {
        let c = state
            .engine
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .database_collation()
            .to_string();
        eprintln!("spg-server: database collation {c:?}");
    }

    spawn_optional_listeners(&state);

    // v5.2.2: background freezer. Polls every tick; if hot-tier byte
    // sum exceeds `SPG_HOT_TIER_BYTES` (default 4 GiB), demotes a
    // batch of rows from the largest table with a BTree integer-PK
    // index. Opt-out via `SPG_FREEZER_DISABLE=1` for tests that
    // don't want background mutations under them.
    let mut workers: Vec<&'static str> = Vec::new();
    if freezer::spawn(Arc::clone(&state)).is_none() {
        eprintln!("spg-server: freezer disabled via SPG_FREEZER_DISABLE");
    } else {
        workers.push("freezer");
    }

    // v5.4.1: background flusher. In async-commit mode (env
    // `SPG_SYNCHRONOUS_COMMIT=off`, or a session's SQL
    // `SET synchronous_commit = off` after v7.37.15) it emits a
    // v5.4.0 `durability_checkpoint` WAL marker every
    // `SPG_FLUSHER_INTERVAL_US` µs (default 200 µs) so crash
    // recovery can identify how much of the async-commit window
    // had reached fsync at kill time. Always spawned since
    // v7.37.15, but dormant (no markers, no fsync) until async
    // commits actually happen.
    let _ = flusher::spawn(Arc::clone(&state));
    workers.push("flusher");

    // v7.39 (round 173): background autovacuum worker — the other
    // half of the inline-off flip above. Spawned under the same
    // `SPG_AUTOVACUUM` predicate so there is never a state where
    // neither the statement path nor a worker vacuums.
    if autovacuum_enabled {
        let _ = autovacuum::spawn(Arc::clone(&state));
        workers.push("autovacuum worker");
    }
    let _ = BACKGROUND_WORKERS.set(workers);

    // v4.33 graceful shutdown: keep the blocking accept loop the
    // original code had (the per-connection timing is sensitive —
    // a polling listener changed the order in which max_connections
    // saw probe/handshake handlers release their slots and broke
    // `tests/e2e_limits::max_connections_*`). A dedicated wake-up
    // thread watches SHUTDOWN_FLAG and self-connects once when it
    // fires; that unblocks the next accept() and the loop's own
    // flag check breaks out cleanly.
    spawn_shutdown_waker(&listener)?;
    for stream in listener.incoming() {
        if SHUTDOWN_FLAG.load(Ordering::Acquire) {
            drop(stream); // close the wake-up socket without handling it
            break;
        }
        let mut stream = stream?;
        // v4.2 max_connections: try to claim a slot. On full, emit a
        // clear error frame and drop the socket. Doing the check
        // *after* accept costs us one extra accept+close per
        // overflow, but keeps the listener responsive to the
        // currently-allowed clients (an unbounded accept queue would
        // pile up).
        let guard = ConnectionGuard::try_claim(&state);
        let Some(guard) = guard else {
            let peer = stream.peer_addr().ok();
            let _ = write_frame(
                &mut stream,
                &build_error_response(&format!(
                    "max_connections reached ({} active)",
                    state.limits.max_connections.unwrap_or(0)
                )),
            );
            eprintln!("spg-server: rejected {peer:?}: max_connections reached");
            continue;
        };
        let state_for_thread = Arc::clone(&state);
        thread::spawn(move || {
            let _guard = guard; // released when this thread exits
            let peer = stream.peer_addr().ok();
            if let Err(e) = handle(stream, &state_for_thread) {
                eprintln!("spg-server: conn {peer:?}: {e}");
            }
        });
    }
    drain_connections(&state);
    Ok(())
}

/// v7.33 (D) — spawn the env-gated auxiliary listeners / workers split
/// out of `run`: the PG-wire and MySQL-wire compatibility listeners, the
/// observability HTTP endpoint, the master-side replication listener, and
/// follower mode. Each is opt-in via its own env var (except the
/// Dockerfile's default `SPG_PG_ADDR`); absent var = no port, no thread.
/// Pure extraction — behaviour is identical to the inline block.
/// v7.33 (D) — restore the engine from the snapshot file (or start
/// fresh), split out of `run`. On an existing db file: restore the v4
/// envelope (or bare v3 catalog), then load the sidecar manifest and
/// auto-preload its cold-tier segments into `cold_segment_paths`,
/// returning the manifest's WAL baseline (0 = replay from start, the
/// legacy default). The clock / salt / query-limit builders are applied
/// by the caller. Pure extraction.
fn restore_engine(
    db_path: Option<&Path>,
    cold_segment_paths: &mut BTreeMap<u32, PathBuf>,
) -> std::io::Result<(Engine, u64)> {
    let mut manifest_wal_baseline: u64 = 0;
    let mut engine = match db_path {
        Some(p) if p.exists() => {
            let bytes = fs::read(p)?;
            let path_str = p.display();
            // v4.1: snapshot may be either a v4.1 envelope (catalog +
            // users) or the bare v3.x catalog blob. `restore_envelope`
            // handles both transparently — v3.x files keep loading.
            let mut engine = Engine::restore_envelope(&bytes)
                .map_err(|e| std::io::Error::other(format!("restore from {path_str}: {e}")))?;
            eprintln!(
                "spg-server: restored {} table(s), {} user(s) from {path_str}",
                engine.catalog().table_count(),
                engine.users().len()
            );
            // v5.3.1: load the sidecar manifest, if any. Verifies the
            // snapshot CRC matches what we just read, then auto-
            // preloads every recorded cold-tier segment. Returns 0
            // (= legacy "replay from start") when no usable manifest
            // exists, so old deployments boot identical to v5.2.
            manifest_wal_baseline =
                load_manifest_and_preload_cold(&mut engine, p, &bytes, cold_segment_paths);
            engine
        }
        Some(p) => {
            eprintln!(
                "spg-server: db file {} does not exist yet — starting fresh",
                p.display()
            );
            Engine::new()
        }
        None => Engine::new(),
    };
    // v7.38.18 — read the hba file NOW, not at the first connection.
    //
    // `hba_rules` is a `OnceLock`, so leaving it to the first client
    // meant a malformed security file started the server happily and
    // failed hours later, on whoever happened to connect. Measured:
    // with a `kerberos` method the server came up and printed its
    // listen address. A file that will not parse has to stop the start.
    let _ = hba_rules();
    Ok((engine, manifest_wal_baseline))
}

/// v7.38.18 (G5) — one reading of a boolean environment switch.
///
/// SPG had two. `SPG_AUTOVACUUM` took `0`, `false` or `off` as off;
/// `SPG_WAL_FULLFSYNC`, `SPG_PGWIRE_TIMING`, `SPG_PGWIRE_TRACE` and
/// `SPG_FREEZER_DISABLE` took only `0`, so every other spelling meant
/// ON — including the word `false`.
///
/// For the fsync knob that misreading is the safe direction; for
/// `SPG_FREEZER_DISABLE` it is not. An operator writing
/// `SPG_FREEZER_DISABLE=false`, meaning *do not disable it*, disabled
/// it. Nothing said so.
///
/// These are PostgreSQL's own spellings for a boolean GUC, which is the
/// vocabulary an operator arrives with. `None` for unset or for a value
/// in neither list, so each caller keeps deciding what its own default
/// is rather than inheriting one from here.
pub(crate) fn env_bool(raw: Option<&str>) -> Option<bool> {
    let v = raw?.trim();
    if v.is_empty() {
        return None;
    }
    const OFF: [&str; 4] = ["0", "off", "false", "no"];
    const ON: [&str; 4] = ["1", "on", "true", "yes"];
    if OFF.iter().any(|w| v.eq_ignore_ascii_case(w)) {
        return Some(false);
    }
    if ON.iter().any(|w| v.eq_ignore_ascii_case(w)) {
        return Some(true);
    }
    None
}

/// v7.38.18 — the parsed `pg_hba.conf`, read once.
///
/// `SPG_HBA_FILE` names it. Absent or empty means no rules, which is
/// what every deployment before this version had; a file that will not
/// parse is a startup FAILURE rather than a warning, because a
/// half-read security file is worse than none — a `reject` line that
/// was skipped reads as permission.
pub(crate) fn hba_rules() -> &'static hba::Hba {
    static HBA: std::sync::OnceLock<hba::Hba> = std::sync::OnceLock::new();
    HBA.get_or_init(|| {
        let Some(path) = env::var(HBA_FILE_ENV).ok().filter(|p| !p.trim().is_empty()) else {
            return hba::Hba::default();
        };
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            eprintln!("spg-server: fatal: cannot read {HBA_FILE_ENV}={path}: {e}");
            std::process::exit(1);
        });
        hba::Hba::parse(&text).unwrap_or_else(|e| {
            eprintln!("spg-server: fatal: {path}: {e}");
            std::process::exit(1);
        })
    })
}

/// See [`AUTOVACUUM_ENV`].
pub(crate) const HBA_FILE_ENV: &str = "SPG_HBA_FILE";

/// v7.38.18 (G5) — the switch names these decisions read.
///
/// A const rather than a literal at each call site, because the NAME is
/// half of what a switch promises and a typo in it is silent: the
/// variable an operator sets is simply never found. Naming it once puts
/// it somewhere a test can assert, which is also what makes the
/// runtime-switch register report these as exercised — the register
/// looks for the name, and before this the tests pinned the decision
/// without ever mentioning which variable reaches it.
pub(crate) const AUTOVACUUM_ENV: &str = "SPG_AUTOVACUUM";
/// See [`AUTOVACUUM_ENV`].
pub(crate) const WAL_FULLFSYNC_ENV: &str = "SPG_WAL_FULLFSYNC";
/// See [`AUTOVACUUM_ENV`].
pub(crate) const FREEZER_DISABLE_ENV: &str = "SPG_FREEZER_DISABLE";

/// v7.38.18 (G5) — does `SPG_AUTOVACUUM` leave autovacuum on?
///
/// On unless the operator says otherwise, which is what an unset
/// variable has always meant here. Separated from the environment so
/// the decision can be tested: the register listed this switch as
/// exercised by nothing, and it decides whether a database reclaims its
/// own dead rows.
pub(crate) fn autovacuum_enabled_from(raw: Option<&str>) -> bool {
    env_bool(raw).unwrap_or(true)
}

/// v7.38.18 (G5) — does `SPG_WAL_FULLFSYNC` force the stronger sync?
///
/// Off unless asked for: the default is `F_BARRIERFSYNC`, which
/// r702-SW measured at 43 ms against FULLFSYNC's 433 ms. A deployer who
/// asks for the stronger one is asking about durability, so the reading
/// has to be the one they expect — `=false` used to mean ON here.
pub(crate) fn wal_fullfsync_from(raw: Option<&str>) -> bool {
    env_bool(raw).unwrap_or(false)
}

/// v7.38.18 (G5) — does `SPG_FREEZER_DISABLE` stop the freezer?
///
/// The one where the old reading was dangerous rather than merely
/// surprising: every value but `0` meant ON, so an operator writing
/// `=false` — *do not disable it* — disabled it, and nothing said so.
pub(crate) fn freezer_disabled_from(raw: Option<&str>) -> bool {
    env_bool(raw).unwrap_or(false)
}

/// v7.38.18 (S1) — the first of the locale variables that names
/// something, separated from the environment so the ORDER can be tested.
///
/// `SPG_LC_COLLATE` first, so a deployer can say it without touching the
/// process locale; then `LC_ALL`, `LC_COLLATE`, `LANG`, which is POSIX's
/// precedence and `initdb`'s. A blank value is not a value — a container
/// that exports `LANG=` falls through rather than recording an empty
/// string as a collation.
fn pick_collation_env(get: impl Fn(&str) -> Option<String>) -> Option<String> {
    ["SPG_LC_COLLATE", "LC_ALL", "LC_COLLATE", "LANG"]
        .into_iter()
        .find_map(|k| get(k).filter(|v| !v.trim().is_empty()))
}

/// v7.38.18 (S1) — record the collation a NEW database is created with.
///
/// Read the way `initdb` reads it: `SPG_LC_COLLATE` first, so a deployer
/// can say it without touching the process locale, then `LC_ALL`,
/// `LC_COLLATE`, `LANG` — POSIX's own precedence, and the environment a
/// stock PostgreSQL would have been initialised from on the same host.
///
/// A database that already has one keeps it, silently, because that is
/// what its index keys were built under. Only a MISMATCH is worth
/// saying anything about, and it is worth saying loudly: the server has
/// been told one thing and the data on disk says another.
///
/// An unset environment leaves `C`, which is every database written
/// before this existed and every container that sets no locale.
fn apply_database_collation(engine: &mut Engine) {
    let Some(name) = pick_collation_env(|k| env::var(k).ok()) else {
        return;
    };
    let name = name.trim();
    match engine.set_database_collation(name) {
        // v7.38.18 — this used to announce the collation here, and the
        // announcement could stop being true before the server took a
        // connection: replay of a `CREATE DATABASE … LC_COLLATE` runs
        // after this and replaces it while the database is still empty.
        // Measured: a start under `LANG=en_US.UTF-8` printed
        // `database collation "en_US.UTF-8"` and then served
        // `de_DE.utf8`. The effective one is reported once, below
        // `listening on`, where nothing can move it afterwards.
        Ok(true) => {}
        Ok(false) => {}
        Err(e) => eprintln!(
            "spg-server: keeping the database collation it was created with \
             ({:?}); {name:?} was asked for and refused: {e}",
            engine.database_collation()
        ),
    }
}

/// v7.33 (D) — replay the WAL onto the loaded snapshot, split out of
/// `run`. Honours PITR `SPG_REPLAY_UPTO` (byte-offset cap) and the
/// manifest baseline (skip bytes already folded into the snapshot), and
/// auto-rolls-back an open TX at end-of-WAL. Truncated trailing entries
/// (crash mid-fsync) drop with a warning, not a fatal. When the WAL file
/// is absent it is created empty so the later append open needs no
/// `create` branch. Pure extraction.
/// 9.2.0 — a follower's recovery leaves the transactions its log ends in
/// open and returns them: they are its primary's, still running, and
/// their remaining records arrive when streaming resumes. Rolled back
/// here, a transaction that spanned the follower's restart committed on
/// the follower without its first half.
fn replay_wal_into_engine(
    engine: &mut Engine,
    wal_path: Option<&Path>,
    manifest_wal_baseline: u64,
) -> std::io::Result<Recovered> {
    let follower = env::var("SPG_FOLLOW_OF").is_ok_and(|v| !v.is_empty());
    let mut replay_state = crate::wal_session::ReplayState::follower_boot();
    // Truncated entries (server crash mid-fsync) abort the loop with a
    // warning rather than fatal — the already-applied prefix wins, the
    // trailing partial entry is dropped. An open TX at end-of-WAL is
    // auto-rolled-back.
    if let Some(p) = wal_path
        && p.exists()
    {
        let mut bytes = fs::read(p)?;
        let file_len = bytes.len();
        let mut pitr_capped = false;
        let mut baseline_past_end = false;
        // v4.25 PITR: SPG_REPLAY_UPTO caps replay at a specific
        // byte offset of the WAL. Anything past that offset is
        // ignored on this boot — operator's restore mechanism.
        // 0 is a meaningful value (= "snapshot only, skip all WAL"),
        // so this parser doesn't reuse parse_env_u64's `n > 0` filter.
        if let Ok(s) = env::var("SPG_REPLAY_UPTO")
            && let Ok(upto) = s.trim().parse::<u64>()
        {
            let upto_usize = usize::try_from(upto).unwrap_or(usize::MAX);
            if bytes.len() > upto_usize {
                eprintln!(
                    "spg-server: PITR — truncating WAL replay at offset {upto} \
                     (of {} total bytes)",
                    bytes.len()
                );
                bytes.truncate(upto_usize);
                pitr_capped = true;
            }
        }
        // v5.3.1: skip WAL bytes before the manifest's recorded
        // baseline. Those bytes have already been incorporated into
        // the snapshot we just restored — replaying them would
        // double-insert. v5.3.2 physically truncates the WAL file
        // up to the same offset for disk reclaim; v5.3.1 only
        // optimises replay time.
        let baseline_usize = usize::try_from(manifest_wal_baseline).unwrap_or(usize::MAX);
        // Where `bytes` starts inside the file once the drain below has
        // run: what the cut at the end has to add back.
        let replay_from = if baseline_usize > 0 && baseline_usize <= bytes.len() {
            baseline_usize
        } else {
            0
        };
        if baseline_usize > 0 && baseline_usize <= bytes.len() {
            eprintln!(
                "spg-server: manifest skip — WAL replay starts at offset {manifest_wal_baseline} \
                 (of {} total bytes)",
                bytes.len()
            );
            bytes.drain(..baseline_usize);
        } else if baseline_usize > bytes.len() {
            // Manifest baseline is past EOF — the WAL file shrank
            // between checkpoint write and this boot. Defensive
            // fallback: replay the whole file. Data isn't lost,
            // just re-applied (and the auto-rollback at end-of-WAL
            // handles any mid-TX leftover).
            // 9.2.0 — a checkpoint that stopped after starting the new
            // file leaves exactly this (see `perform_checkpoint`); the
            // manifest is rewritten once recovery is done, before the
            // file can grow past the stale baseline.
            baseline_past_end = true;
            eprintln!(
                "spg-server: manifest WAL baseline {manifest_wal_baseline} exceeds file size {}; \
                 replaying from start as a safety net",
                bytes.len()
            );
        }
        let replay = if follower {
            crate::wal::replay_wal_bytes_with(&bytes, engine, &mut replay_state)?
        } else {
            crate::wal::replay_wal_bytes_reporting(&bytes, engine)?
        };
        let applied = replay.applied;
        // 9.0.4 — cut the file where recovery stopped reading.
        //
        // A damaged tail is not an error any more (see the CRC branch in
        // `replay_wal_bytes_reporting`), and leaving it in place would
        // make the next append land BEHIND it: the record would be
        // durable on disk and invisible to the restart after this one.
        // A database that had once run out of disk hit exactly this.
        // Never when PITR shortened the replay — those bytes are being
        // held back on purpose, not dropped.
        if replay.valid_bytes < bytes.len()
            && !pitr_capped
            && !crate::wal::zeros_from(&bytes, replay.valid_bytes)
        {
            let keep = replay_from + replay.valid_bytes;
            eprintln!(
                "spg-server: cutting the WAL at offset {keep} — the {} byte(s) past it                  could not be read and nothing may be written behind them",
                file_len - keep
            );
            let f = fs::OpenOptions::new().write(true).open(p)?;
            f.set_len(keep as u64)?;
            f.sync_all()?;
        }
        // 9.2.0 — and where the records end, at the zeros written ahead of
        // them (`wal_file::WalFile::append`): they are not records, and
        // the next write lands where they begin. Held-back PITR records
        // stay; only the zeros after them go.
        let content = fs::read(p)?;
        let end = crate::wal::records_end(&content);
        if end < content.len() && crate::wal::zeros_from(&content, end) {
            let f = fs::OpenOptions::new().write(true).open(p)?;
            f.set_len(end as u64)?;
            f.sync_all()?;
        }
        eprintln!(
            "spg-server: replayed {} WAL entries from {}",
            applied,
            p.display()
        );
        if follower {
            return Ok(Recovered {
                follower_replay: Some(replay_state),
                folded_to: None,
                baseline_past_end,
            });
        }
        if engine.in_transaction() {
            eprintln!("spg-server: WAL ended mid-transaction — auto-rollback");
            engine
                .execute("ROLLBACK")
                .map_err(|e| std::io::Error::other(format!("post-replay rollback: {e}")))?;
        }
        return Ok(Recovered {
            follower_replay: None,
            folded_to: Some((replay_from + replay.valid_bytes) as u64),
            baseline_past_end,
        });
    } else if let Some(p) = wal_path {
        // Create empty WAL file ahead of time so OpenOptions::append
        // (open_wal_for_append) doesn't need a `create(true)` branch.
        fs::write(p, b"")?;
        eprintln!("spg-server: started fresh WAL at {}", p.display());
    }
    Ok(Recovered {
        follower_replay: None,
        folded_to: Some(0),
        baseline_past_end: false,
    })
}

/// What recovery left behind.
struct Recovered {
    /// A follower's transactions still open at the end of its log.
    follower_replay: Option<crate::wal_session::ReplayState>,
    /// The engine holds every committed effect of the WAL before this
    /// file offset and no transaction is open, so a snapshot of it pairs
    /// with the WAL from here. `None` for a follower, whose open
    /// transactions a snapshot would drop.
    folded_to: Option<u64>,
    /// The manifest's baseline was past the end of the WAL, so the whole
    /// file was replayed and the manifest has to say so.
    baseline_past_end: bool,
}

/// v7.33 (D) — open the WAL file for append + clone its handle for the
/// async-commit flusher's lock-free fsync, split out of `run`. `None`
/// path = WAL disabled. Pure extraction.
#[allow(clippy::type_complexity)]
fn open_wal_for_append(
    wal_path: Option<&Path>,
) -> std::io::Result<(Option<Mutex<wal_file::WalFile>>, Option<Arc<File>>)> {
    match wal_path {
        Some(p) => {
            let file = wal_file::WalFile::open_append(p).map_err(|e| {
                std::io::Error::other(format!("open WAL {} for append: {e}", p.display()))
            })?;
            // v5.4.4 — clone the handle for lock-free fsync from the
            // async-commit flusher. `try_clone` failure (extremely
            // rare; would mean fd exhaustion at startup) degrades
            // gracefully: the flusher falls back to taking the mutex.
            let sync_clone = file.file().try_clone().ok().map(Arc::new);
            Ok((Some(Mutex::new(file)), sync_clone))
        }
        None => Ok((None, None)),
    }
}

fn spawn_optional_listeners(state: &Arc<ServerState>) {
    // v4.3: optional PG-wire compatibility listener. Opt-in via env
    // so a deployment that doesn't need psql / Metabase / DBeaver
    // doesn't pay the extra port + thread.
    // v7.13.0 (C1, mailrs round-5): the Dockerfile sets
    // `SPG_PG_ADDR=0.0.0.0:5432` so the official image is a
    // drop-in PG listener. Local / cargo-test runs keep the
    // pre-v7.13 opt-in behaviour (no listener unless the env var
    // is explicitly set).
    if let Ok(pg_addr) = env::var("SPG_PG_ADDR")
        && !pg_addr.is_empty()
    {
        match pgwire::spawn_listener(&pg_addr, Arc::clone(state)) {
            Ok(pg_local) => eprintln!("spg-server: pg-wire listening on {pg_local}"),
            Err(e) => eprintln!("spg-server: pg-wire failed to start on {pg_addr}: {e}"),
        }
    }

    // v7.17.0 Phase 3.P0-70 — optional MySQL-wire compatibility
    // listener. Opt-in via env so existing deployments don't
    // suddenly grow a third bound port. Plumbed through Segment
    // G as auth (P0-71/P0-72), commands (P0-73..P0-75), binary
    // result rows (P0-76), and SSL upgrade (P0-77) land.
    if let Ok(my_addr) = env::var("SPG_MYSQLWIRE_ADDR")
        && !my_addr.is_empty()
    {
        match mysqlwire::spawn_listener(&my_addr, Arc::clone(state)) {
            Ok(my_local) => eprintln!("spg-server: mysql-wire listening on {my_local}"),
            Err(e) => eprintln!("spg-server: mysql-wire failed to start on {my_addr}: {e}"),
        }
    }

    // v4.13: optional observability HTTP endpoint. /healthz for
    // k8s liveness, /metrics for Prometheus scraping. The
    // listener reads live counters out of state directly via
    // an Arc<ServerState>.
    if let Ok(http_addr) = env::var("SPG_HTTP_ADDR")
        && !http_addr.is_empty()
    {
        match observability::spawn_http(&http_addr, Arc::clone(state)) {
            Ok(http_local) => eprintln!("spg-server: http listening on {http_local}"),
            Err(e) => eprintln!("spg-server: http failed to start on {http_addr}: {e}"),
        }
    }

    // v4.24: optional master-side replication listener. When set,
    // followers can connect and stream the WAL.
    if let Ok(repl_addr) = env::var("SPG_REPL_ADDR")
        && !repl_addr.is_empty()
    {
        match replication::spawn_master_listener(&repl_addr, Arc::clone(state)) {
            Ok(repl_local) => {
                eprintln!("spg-server: replication listening on {repl_local}");
            }
            Err(e) => {
                eprintln!("spg-server: replication failed to start on {repl_addr}: {e}");
            }
        }
    }

    // v4.24: optional follower mode. When set, the server tails
    // the master's WAL and applies it locally. Requires a db_path
    // and wal_path so the snapshot + WAL stream can be persisted
    // (and survive restart).
    if let Ok(master_addr) = env::var("SPG_FOLLOW_OF")
        && !master_addr.is_empty()
    {
        if let (Some(db), Some(wal)) = (state.db_path.clone(), state.wal_path.clone()) {
            let state_for_follower = Arc::clone(state);
            thread::Builder::new()
                .name("spg-follower".into())
                .spawn(move || {
                    replication::run_follower(master_addr, db, wal, state_for_follower);
                })
                .ok();
            eprintln!("spg-server: started as follower");
        } else {
            eprintln!(
                "spg-server: SPG_FOLLOW_OF set but db_path or wal_path missing — \
                 follower mode requires both"
            );
        }
    }
}

/// v4.33: thread that watches `SHUTDOWN_FLAG` and, when it flips,
/// does a one-shot `connect(local_addr)` to wake the main thread's
/// blocking `accept()`. The main loop's own `SHUTDOWN_FLAG` check
/// then sees the flag set and breaks. The self-connection is
/// dropped immediately by the accept-side branch, so it never
/// consumes a `ConnectionGuard` slot or runs a handle thread.
fn spawn_shutdown_waker(listener: &TcpListener) -> std::io::Result<()> {
    let local = listener.local_addr()?;
    thread::Builder::new()
        .name("spg-shutdown-waker".into())
        .spawn(move || {
            while !SHUTDOWN_FLAG.load(Ordering::Acquire) {
                thread::sleep(SHUTDOWN_POLL);
            }
            let _ = TcpStream::connect(local);
        })?;
    Ok(())
}

/// v4.33: wait for in-flight connections to finish, bounded by
/// `SPG_SHUTDOWN_DEADLINE_SEC` (default 30 s). Polled by the main
/// thread after the accept loop breaks on `SHUTDOWN_FLAG`.
fn drain_connections(state: &ServerState) {
    let deadline_sec = state
        .limits
        .shutdown_deadline_sec
        .unwrap_or(DEFAULT_SHUTDOWN_DEADLINE_SEC);
    let started = Instant::now();
    let budget = Duration::from_secs(deadline_sec);
    eprintln!(
        "spg-server: shutdown signal received — draining {} connection(s), deadline {}s",
        state.active_connections.load(Ordering::Acquire),
        deadline_sec,
    );
    tell_connections_we_are_stopping(state);
    loop {
        let active = state.active_connections.load(Ordering::Acquire);
        if active == 0 {
            eprintln!("spg-server: drained — exiting 0");
            return;
        }
        if started.elapsed() >= budget {
            eprintln!(
                "spg-server: drain deadline hit with {active} connection(s) still active — exiting 0"
            );
            return;
        }
        thread::sleep(SHUTDOWN_POLL);
    }
}

/// 9.0.4 — tell every live connection that the server is stopping,
/// before waiting for them to go.
///
/// The drain used to be silent: it stopped accepting, waited for the
/// sessions to end on their own, and exited. A client writing through
/// a deploy therefore saw its socket disappear — psql reports
/// `SSL error: unexpected eof while reading`, and a pool sees an I/O
/// error, which is the one thing it cannot tell apart from the network
/// failing mid-COMMIT. PostgreSQL's fast shutdown names itself:
/// `FATAL 57P01 terminating connection due to administrator command`.
///
/// Latching `terminate` and shutting the read half down is the path
/// `pg_terminate_backend` already takes, so the sentence and the
/// SQLSTATE are the ones that are already pinned. The cancel flag is
/// deliberately NOT set: a statement already under way finishes, and
/// the session says its FATAL at the next message boundary — a drain
/// that interrupts a COMMIT would be trading one defect for a worse
/// one.
fn tell_connections_we_are_stopping(state: &ServerState) {
    let Ok(conns) = state.connections.read() else {
        return;
    };
    for c in conns.iter() {
        c.terminate.store(true, Ordering::Relaxed);
        if let Some(sock) = &c.sock {
            let _ = sock.shutdown(std::net::Shutdown::Read);
        }
    }
}

/// v4.33: register SIGTERM/SIGINT handlers that flip the global
/// shutdown flag. Async-signal-safe: the handler does nothing but a
/// single relaxed atomic store. `libc::signal` returns the previous
/// handler; we ignore the result because we deliberately replace the
/// default `terminate` behavior with a graceful drain.
#[allow(unsafe_code)]
fn install_shutdown_handlers() {
    extern "C" fn handler(_sig: libc::c_int) {
        SHUTDOWN_FLAG.store(true, Ordering::Release);
    }
    // SAFETY: `signal(2)` is async-signal-safe to install. The
    // handler we register only performs an `AtomicBool::store`,
    // itself async-signal-safe (single-word atomic; no locks, no
    // allocation, no reentrancy). Installing the same handler for
    // SIGTERM + SIGINT means systemd's stop signal and a Ctrl-C in
    // the foreground both drive the same drain path.
    unsafe {
        libc::signal(libc::SIGTERM, handler as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, handler as *const () as libc::sighandler_t);
    }
}

/// RAII slot in the `active_connections` counter. `try_claim`
/// returns `None` when the configured `max_connections` cap is
/// already reached; otherwise it bumps the counter and the slot
/// frees on drop.
/// v7.39 (pg_stat knife A) — process-wide mirror of
/// `ServerState.active_connections` for the engine's
/// `BackendCountFn` slot (a plain fn pointer can't capture the Arc).
/// Kept in lock-step by ConnectionGuard claim/drop.
static BACKEND_COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn live_backend_count() -> u32 {
    BACKEND_COUNT.load(Ordering::Relaxed)
}

// v7.39 (read01 pgstatfuncs.c) — per-connection identity for
// pg_backend_pid(). Each pgwire connection runs on its own thread and
// stamps its ConnState.pid here at session start; the engine's
// BackendPidFn slot reads it back during evaluation on that thread.
thread_local! {
    static CONN_PID: std::cell::Cell<u32> = const { std::cell::Cell::new(1) };
}

/// v7.39 (round 323, V24) — strip SPG's internal error-class vocabulary
/// off a message before it reaches a client. `EngineError` / `StorageError`
/// / `EvalError` each prefix their Display with the layer they came from
/// (`unsupported: `, `storage: `, `eval: `, `parse: `, `lex: `, …); neither
/// PG nor MariaDB emits anything of the sort, and the message bodies
/// underneath are already the ones they use. A single error can arrive
/// double-wrapped through the dispatch, so this peels every layer.
pub(crate) fn strip_internal_error_prefixes(msg: &str) -> &str {
    strip_layer_prefixes(msg, true)
}

/// v7.39 (round 701) — the same peeling, with `unsupported: ` left on.
///
/// The caller that keeps it is the one holding the generic 42000: that
/// prefix is the only one of these that carries meaning to a client, and
/// only in that class. The rest — `storage: `, `eval: `, `corrupt on-disk
/// format: `, … — name a LAYER inside SPG and are never part of PG's
/// vocabulary, whatever the SQLSTATE.
///
/// The distinction had been implicit: pgwire skipped the whole peel for
/// 42000, which was written for `unsupported: ` and caught the others by
/// accident. So `COPY nosuch TO STDOUT` reached the client as `storage:
/// relation "nosuch" does not exist`, and round 698's missing sequence as
/// `corrupt on-disk format: …`. Round 698 fixed its case by classifying the
/// message; this fixes the class.
pub(crate) fn strip_layer_prefixes_keeping_unsupported(msg: &str) -> &str {
    strip_layer_prefixes(msg, false)
}

fn strip_layer_prefixes(msg: &str, peel_unsupported: bool) -> &str {
    let mut m = msg;
    loop {
        let next = peel_unsupported
            .then(|| m.strip_prefix("unsupported: "))
            .flatten()
            .or_else(|| m.strip_prefix("storage: "))
            .or_else(|| m.strip_prefix("eval: "))
            .or_else(|| m.strip_prefix("type mismatch: "))
            // v7.39 (read01 round 47) — duplicate-object errors for
            // sequences / views / types still ride StorageError::Corrupt,
            // whose Display adds this banner. A caller that reached here
            // recognised the error, so it is not a corruption report.
            .or_else(|| m.strip_prefix("corrupt on-disk format: "))
            .or_else(|| m.strip_prefix("parse: "))
            // r184 — lexer-level errors ride ParseError as "lex: <message>".
            .or_else(|| m.strip_prefix("lex: "));
        match next {
            Some(n) => m = n,
            None => return m,
        }
    }
}

pub(crate) fn set_conn_pid(pid: u32) {
    CONN_PID.with(|c| c.set(pid));
}

/// v7.39 (round 317, V36) — the ONE connection-id allocator, shared by
/// every wire. A connection's id is what `pg_backend_pid()`,
/// `CONNECTION_ID()`, `pg_stat_activity.pid`, `SHOW PROCESSLIST.Id`, the
/// MySQL handshake greeting and BackendKeyData all report, so it has to
/// be unique among live connections — otherwise a client cannot address
/// one specific backend.
///
/// Both previous schemes failed that:
///   * pgwire derived it from `process::id() + active_connections`, which
///     repeats as soon as one connection leaves and another arrives (the
///     count returns to a value a still-live connection already used);
///   * mysql-wire used the listener's local port, identical for every
///     accepted socket.
///
/// A monotonic counter seeded at the OS pid keeps the PG-shaped look
/// (ids near the process pid) while guaranteeing distinctness for the
/// process's lifetime.
static NEXT_CONN_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub(crate) fn alloc_conn_id() -> u32 {
    let n = NEXT_CONN_ID.fetch_add(1, Ordering::Relaxed);
    // `+ 1` keeps the id clear of session 0 (the embedded / detached slot).
    std::process::id().wrapping_add(n).wrapping_add(1)
}

fn current_backend_pid() -> u32 {
    CONN_PID.with(std::cell::Cell::get)
}

pub(crate) fn backend_count_incr() {
    BACKEND_COUNT.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn backend_count_decr() {
    BACKEND_COUNT.fetch_sub(1, Ordering::Relaxed);
}

pub(crate) struct ConnectionGuard {
    state: Arc<ServerState>,
}

impl ConnectionGuard {
    pub(crate) fn try_claim(state: &Arc<ServerState>) -> Option<Self> {
        let max = state.limits.max_connections;
        loop {
            let current = state.active_connections.load(Ordering::Acquire);
            if let Some(cap) = max
                && current >= cap
            {
                return None;
            }
            if state
                .active_connections
                .compare_exchange_weak(current, current + 1, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                BACKEND_COUNT.fetch_add(1, Ordering::Relaxed);
                return Some(Self {
                    state: Arc::clone(state),
                });
            }
        }
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.state.active_connections.fetch_sub(1, Ordering::AcqRel);
        BACKEND_COUNT.fetch_sub(1, Ordering::Relaxed);
    }
}

fn handle(mut stream: TcpStream, state: &Arc<ServerState>) -> std::io::Result<()> {
    let _ = stream.set_nodelay(true);
    // v4.5 idle timeout: when set, OS-level read timeout closes the
    // connection automatically. read() will return WouldBlock /
    // TimedOut after the budget; the outer loop translates that into
    // a clean exit.
    if let Some(secs) = state.limits.idle_timeout_sec {
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(secs)));
    }
    let mut buf: Vec<u8> = Vec::with_capacity(READ_CHUNK);
    let mut chunk = [0u8; READ_CHUNK];
    // v4.1: per-connection role.
    //   `None` = unauthenticated, must `AUTH` (legacy) or `AuthUser` first
    //   `Some(Role::Admin)` etc. = authenticated, dispatch enforces caps
    // Open mode (no SPG_PASSWORD + no users in catalog) starts as
    // `Some(Admin)`. Single-password mode starts as `None` and `Auth`
    // promotes to `Admin`. Multi-user mode (engine has users) starts as
    // `None` and only `AuthUser` is accepted.
    let mut role = initial_role(state)?;
    // v4.0: per-connection transaction state. BEGIN sets this to
    // true; COMMIT / ROLLBACK clear it. While true the dispatch path
    // takes the engine *write* lock for every statement on this
    // connection so the TX state stays consistent across reads and
    // writes inside the transaction.
    let mut in_tx = false;
    // 9.2.0 — a connection of its own: an id, a transaction slot and a
    // session, as pgwire and MySQL connections have had since v7.39. The
    // native protocol ran every connection in session 0 and transaction
    // slot 0, so one connection's `SET search_path` sent another's writes
    // to that schema, and its records reached the log untagged: recovery
    // ran them all in one session and one transaction, so another
    // connection's autocommit write made during this one's transaction was
    // taken back with it.
    let conn = native_conn(state, &stream);
    let _guard = NativeConnGuard {
        state,
        conn: Arc::clone(&conn),
    };

    loop {
        let n = match stream.read(&mut chunk) {
            Ok(n) => n,
            // v4.5: idle read timeout (or any explicit OS read
            // timeout) closes the connection cleanly.
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                let _ = write_frame(
                    &mut stream,
                    &build_error_response("idle timeout reached, closing connection"),
                );
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);

        loop {
            match decode(&buf) {
                Ok((frame, consumed)) => {
                    buf.drain(..consumed);
                    dispatch(&mut stream, &frame, state, &mut role, &mut in_tx, &conn)?;
                }
                Err(FrameError::ShortHeader | FrameError::ShortPayload) => break,
                Err(e) => {
                    let _ = write_frame(&mut stream, &build_error_response(&e.to_string()));
                    return Err(std::io::Error::other(e.to_string()));
                }
            }
        }
    }
}

/// 9.2.0 — a native-protocol connection's id, transaction slot and
/// session, registered with the others (see `handle`).
fn native_conn(state: &Arc<ServerState>, stream: &TcpStream) -> Arc<ConnState> {
    let pid = alloc_conn_id();
    let tx_id = match state.engine.write() {
        Ok(mut e) => {
            e.set_current_session(pid);
            e.alloc_tx_id()
        }
        Err(_) => spg_engine::IMPLICIT_TX,
    };
    let conn = Arc::new(ConnState {
        tx_id,
        pid,
        user: String::new(),
        started_at_us: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX)),
        current_sql: RwLock::new(String::new()),
        wait_event: std::sync::atomic::AtomicU8::new(0),
        last_query_start_us: std::sync::atomic::AtomicI64::new(0),
        in_transaction: AtomicBool::new(false),
        application_name: RwLock::new(String::new()),
        startup_app_name: String::new(),
        client_addr: stream.peer_addr().ok(),
        database: RwLock::new(String::new()),
        cancel_secret: crate::pgwire::new_cancel_secret(),
        cancel_flag: AtomicBool::new(false),
        terminate: AtomicBool::new(false),
        sock: stream.try_clone().ok(),
        notify_queue: Mutex::new(Vec::new()),
        tx_unlogged: AtomicBool::new(false),
        wal_session_open: AtomicBool::new(false),
        tx_logged: AtomicBool::new(false),
        tx_wrote: AtomicBool::new(false),
    });
    set_conn_pid(pid);
    if let Ok(mut conns) = state.connections.write() {
        conns.push(Arc::clone(&conn));
    }
    backend_count_incr();
    conn
}

/// Takes a native connection out of the registry when it ends, rolling
/// back the transaction it left open and ending its session (in the log
/// too), as the other wires do.
struct NativeConnGuard<'a> {
    state: &'a Arc<ServerState>,
    conn: Arc<ConnState>,
}

impl Drop for NativeConnGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut conns) = self.state.connections.write() {
            conns.retain(|x| !Arc::ptr_eq(x, &self.conn));
        }
        backend_count_decr();
        if let Ok(mut engine) = self.state.engine.write() {
            if engine.is_tx_open(self.conn.tx_id) {
                let _ = engine.execute_in("ROLLBACK", self.conn.tx_id); // an open transaction always rolls back
            }
            crate::wal_session::log_session_end(self.state, &self.conn);
            engine.end_session(self.conn.pid);
        }
    }
}

/// Auth mode is decided per-connection at handshake time:
///
/// - engine has users → **multi-user RBAC**: start `None`, only
///   `Op::AuthUser` can authenticate.
/// - else `state.password` is set → **legacy single-password**: start
///   `None`, `Op::Auth` promotes to `Admin`.
/// - else → **open**: start `Some(Admin)`, every op allowed.
fn initial_role(state: &ServerState) -> std::io::Result<Option<Role>> {
    let has_users = {
        let engine = state
            .engine
            .read()
            .map_err(|_| std::io::Error::other("engine rwlock poisoned"))?;
        !engine.users().is_empty()
    };
    if has_users || state.password.is_some() {
        Ok(None)
    } else {
        Ok(Some(Role::Admin))
    }
}

/// Caller already passed the unauthenticated gate at the top of
/// `dispatch`; the panic is unreachable in practice but cheaper than
/// threading another error path through every write-gated branch.
fn current_role(role: Option<Role>) -> Role {
    role.expect("dispatch already gated on role.is_some()")
}

/// True for `CREATE USER ...` and `DROP USER ...` — the v4.1
/// admin-only DDL. Cheap byte peek (two case-insensitive idents
/// separated by whitespace). False negatives just route to the
/// regular write gate; false positives reject a query the user
/// would have been allowed to run, so we're conservative: only
/// match when both keywords are present in the expected order.
fn sql_is_user_mgmt(sql: &str) -> bool {
    let lower = sql.trim_start().to_ascii_lowercase();
    (lower.starts_with("create ") && lower["create ".len()..].trim_start().starts_with("user"))
        || (lower.starts_with("drop ") && lower["drop ".len()..].trim_start().starts_with("user"))
}

/// v4.34: true when the statement controls transaction boundaries
/// (`BEGIN` / `START TRANSACTION` / `COMMIT` / `ROLLBACK` /
/// `SAVEPOINT` / `RELEASE`). The auto-commit BEGIN..COMMIT wrap
/// must skip these — wrapping a client `BEGIN` would nest two
/// transactions; wrapping a `COMMIT`/`ROLLBACK` would tear down the
/// client's own TX before its body runs. Over-broad matches just
/// disable the wrap for that one statement (no correctness impact —
/// the original v4.30 preflight still gates the chaos path).
/// v7.39 (round 178) — does this SQL text mutate data? Used by the
/// durability paths to decide whether a `QueryResult::Rows` outcome
/// is a DML-with-RETURNING (must be WAL-appended + committed) or a
/// plain read (nothing to persist). The WITH arm is a conservative
/// substring probe: a false positive only appends a harmless
/// replayed statement to the WAL.
/// 9.2.0 — does a statement that answered rows have to be logged: DML
/// with RETURNING, or a call whose effect has to survive a crash
/// (`spg_engine::LOGGED_CALL_NEEDLES`).
pub(crate) fn rows_are_logged(sql: &str) -> bool {
    if sql_is_dmlish(sql) {
        return true;
    }
    let b = sql.as_bytes();
    // No parenthesis, no call: one pass instead of one per name (a
    // `SELECT … FOR UPDATE` answers rows on every transaction).
    if !b.contains(&b'(') {
        return false;
    }
    spg_engine::LOGGED_CALL_NEEDLES
        .iter()
        .any(|n| b.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n)))
}

pub(crate) fn sql_is_dmlish(sql: &str) -> bool {
    let verb = sql
        .trim_start()
        .split_ascii_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match verb.as_str() {
        "insert" | "update" | "delete" | "merge" => true,
        "with" => {
            let lower = sql.to_ascii_lowercase();
            ["insert", "update", "delete", "merge"]
                .iter()
                .any(|kw| lower.contains(kw))
        }
        _ => false,
    }
}

fn sql_is_tx_control(sql: &str) -> bool {
    let lower = sql.trim_start().to_ascii_lowercase();
    let first_word = lower
        .split(|c: char| c.is_whitespace() || c == ';')
        .next()
        .unwrap_or("");
    matches!(
        first_word,
        "begin" | "start" | "commit" | "rollback" | "savepoint" | "release" | "end"
    )
}

/// True for statements that mutate no engine state — exactly the set
/// `Engine::execute_readonly` accepts. Cheap byte peek (skip leading
/// whitespace, ASCII-case-fold the first alphabetic run); over-broad
/// hits (e.g. a column literally named "select") just take the read
/// path and engine returns `WriteRequired` if wrong — caller falls
/// back. False negatives are fine (cost: one extra write lock).
fn sql_is_read_only(sql: &str) -> bool {
    let bytes = sql.as_bytes();
    let mut i = 0;
    while i < bytes.len()
        && (bytes[i] == b' ' || bytes[i] == b'\t' || bytes[i] == b'\n' || bytes[i] == b'\r')
    {
        i += 1;
    }
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
        i += 1;
    }
    let kw = &bytes[start..i];
    matches!(kw.len(), 4 | 6) && {
        let mut lower = [0u8; 6];
        for (k, b) in kw.iter().enumerate() {
            lower[k] = b.to_ascii_lowercase();
        }
        let s = &lower[..kw.len()];
        (s == b"select" || s == b"show") && !select_writes_into(bytes)
    }
}

/// v7.38.19 — `SELECT … INTO t` starts with `SELECT` and creates a
/// table.
///
/// `sql_is_read_only` above says an over-broad hit "just takes the read
/// path and engine returns `WriteRequired` if wrong — caller falls
/// back". The engine does return it; **the caller does not fall back**,
/// so the client gets `statement requires a write lock (use execute,
/// not execute_readonly)` -- an internal message, for a statement
/// PostgreSQL answers `SELECT 3`.
///
/// The comment has described a recovery that is not there for as long as
/// it has existed, and nothing noticed because until this version SPG
/// could not parse `SELECT … INTO` at all: the statement failed earlier,
/// in the parser, and never reached the claim.
///
/// Word-boundary matching rather than a substring: `SELECT into_col FROM
/// t` and `SELECT x FROM points_into` are ordinary reads.
fn select_writes_into(bytes: &[u8]) -> bool {
    let n = bytes.len();
    let mut i = 0;
    while i + 4 <= n {
        if bytes[i].eq_ignore_ascii_case(&b'i')
            && bytes[i + 1].eq_ignore_ascii_case(&b'n')
            && bytes[i + 2].eq_ignore_ascii_case(&b't')
            && bytes[i + 3].eq_ignore_ascii_case(&b'o')
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_')
            && (i + 4 == n || !bytes[i + 4].is_ascii_alphanumeric() && bytes[i + 4] != b'_')
        {
            return true;
        }
        i += 1;
    }
    false
}

/// v6.1.8 — `effective_wal_level` discriminant. `replica`
/// (default) and `logical` are the only legal values, matching
/// PG semantics. Stored as a `u8` in `ServerState::wal_level`
/// so reads are lock-free; transitions go through `SET`.
pub(crate) const WAL_LEVEL_REPLICA: u8 = 0;
pub(crate) const WAL_LEVEL_LOGICAL: u8 = 1;

/// v6.1.8 — parse the `SPG_WAL_LEVEL` env var at startup.
/// Defaults to `replica` on absence or unknown value (loud
/// warning so a typo doesn't silently downgrade).
fn parse_wal_level_env() -> u8 {
    match std::env::var("SPG_WAL_LEVEL")
        .ok()
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        None | Some("") | Some("replica") => WAL_LEVEL_REPLICA,
        Some("logical") => WAL_LEVEL_LOGICAL,
        Some(other) => {
            eprintln!(
                "spg-server: SPG_WAL_LEVEL={other:?} unknown — defaulting to replica. \
                 Valid values: replica, logical"
            );
            WAL_LEVEL_REPLICA
        }
    }
}

/// v6.1.8 — render the current wal_level as the SQL-surface
/// string. Used by `SHOW effective_wal_level`.
pub(crate) fn wal_level_label(v: u8) -> &'static str {
    match v {
        WAL_LEVEL_LOGICAL => "logical",
        _ => "replica",
    }
}

/// v6.1.8 — cheap prefix-match for `SET effective_wal_level`.
fn sql_looks_like_set_wal_level(sql: &str) -> bool {
    let trimmed = sql.trim_start().to_ascii_lowercase();
    trimmed.starts_with("set effective_wal_level")
}

/// v6.1.8 — cheap prefix-match for `SHOW effective_wal_level`.
fn sql_looks_like_show_wal_level(sql: &str) -> bool {
    let trimmed = sql.trim_start().to_ascii_lowercase();
    trimmed == "show effective_wal_level"
        || trimmed.starts_with("show effective_wal_level ")
        || trimmed.starts_with("show effective_wal_level;")
}

/// v6.1.8 — extract the value side of `SET effective_wal_level = '<v>'`.
/// Trims surrounding quotes (PG-style) and case-folds. Returns
/// `Err(msg)` for malformed input.
fn parse_set_wal_level_value(sql: &str) -> Result<u8, String> {
    let lower = sql.trim().to_ascii_lowercase();
    let rest = lower
        .strip_prefix("set effective_wal_level")
        .ok_or_else(|| "expected `set effective_wal_level …`".to_string())?
        .trim_start();
    // Accept `=` or `to` between the name and the value.
    let val_part = if let Some(r) = rest.strip_prefix('=') {
        r.trim()
    } else if let Some(r) = rest.strip_prefix("to ") {
        r.trim()
    } else {
        return Err("expected `=` or `TO` after effective_wal_level".to_string());
    };
    let value = val_part
        .trim_matches(|c: char| matches!(c, '\'' | '"' | ';'))
        .trim();
    match value {
        "replica" => Ok(WAL_LEVEL_REPLICA),
        "logical" => Ok(WAL_LEVEL_LOGICAL),
        other => Err(format!(
            "unknown effective_wal_level {other:?}; expected `replica` or `logical`"
        )),
    }
}

/// v6.1.8 — handler for the SET intercept. Updates the global
/// `wal_level` atomic and emits CommandComplete.
fn handle_set_wal_level(
    stream: &mut TcpStream,
    state: &Arc<ServerState>,
    sql: &str,
) -> std::io::Result<()> {
    match parse_set_wal_level_value(sql) {
        Ok(level) => {
            state.wal_level.store(level, Ordering::Release);
            emit_result(
                stream,
                Ok(spg_engine::QueryResult::CommandOk {
                    affected: 1,
                    modified_catalog: false,
                }),
            )
        }
        Err(msg) => write_frame(stream, &build_error_response(&msg)),
    }
}

/// v6.1.8 — handler for the SHOW intercept. Returns a single
/// row `(effective_wal_level TEXT NOT NULL)`.
fn handle_show_wal_level(stream: &mut TcpStream, state: &Arc<ServerState>) -> std::io::Result<()> {
    let level = state.wal_level.load(Ordering::Acquire);
    let row = vec![Row::new(vec![Value::text(wal_level_label(level))])];
    let columns = vec![ColumnSchema::new(
        "effective_wal_level",
        DataType::Text,
        false,
    )];
    emit_result(
        stream,
        Ok(spg_engine::QueryResult::Rows { columns, rows: row }),
    )
}

/// v6.1.7 — cheap prefix-match for `WAIT FOR`. The wire-layer
/// intercept only re-parses the SQL when this returns true, so
/// the cost on every non-WAIT query is a tiny first-word scan.
fn sql_looks_like_wait_for(sql: &str) -> bool {
    let trimmed = sql.trim_start();
    if trimmed.len() < 4 {
        return false;
    }
    trimmed.as_bytes()[..4]
        .iter()
        .zip(b"WAIT")
        .all(|(a, b)| a.to_ascii_uppercase() == *b)
        && trimmed
            .as_bytes()
            .get(4)
            .is_some_and(u8::is_ascii_whitespace)
}

/// v6.1.7 — WAIT FOR WAL POSITION handler. Polls
/// `lag_state.follower_applied_pos` at 5 ms cadence until the
/// target is reached or the optional timeout elapses. Returns
/// CommandComplete with `affected=1` on reach, `affected=0` on
/// timeout — clients distinguish the two via the count.
fn handle_wait_for_wal_position(
    stream: &mut TcpStream,
    state: &Arc<ServerState>,
    target: u64,
    timeout_ms: Option<u64>,
) -> std::io::Result<()> {
    const POLL: std::time::Duration = std::time::Duration::from_millis(5);
    let deadline =
        timeout_ms.map(|ms| std::time::Instant::now() + std::time::Duration::from_millis(ms));
    loop {
        let current = state.lag_state.follower_applied_pos.load(Ordering::Acquire);
        if current >= target {
            return emit_result(
                stream,
                Ok(spg_engine::QueryResult::CommandOk {
                    affected: 1,
                    modified_catalog: false,
                }),
            );
        }
        if let Some(d) = deadline
            && std::time::Instant::now() >= d
        {
            return emit_result(
                stream,
                Ok(spg_engine::QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                }),
            );
        }
        std::thread::sleep(POLL);
    }
}

#[allow(clippy::too_many_lines)] // big dispatch table, splitting would scatter the per-op gates
fn dispatch(
    stream: &mut TcpStream,
    frame: &Frame,
    state: &Arc<ServerState>,
    role: &mut Option<Role>,
    in_tx: &mut bool,
    conn: &ConnState,
) -> std::io::Result<()> {
    // Gate every non-Ping / non-Auth op until the connection has
    // authenticated. Ping stays accessible so health probes still work
    // (matches Valkey/Redis policy).
    if role.is_none() && !matches!(frame.op, Op::Ping | Op::Auth | Op::AuthUser) {
        return write_frame(
            stream,
            &build_error_response("authentication required: send AUTH first"),
        );
    }
    match frame.op {
        Op::Ping => write_frame(stream, &Frame::pong()),
        Op::Auth => {
            let candidate = match parse_auth(frame) {
                Ok(s) => s,
                Err(e) => return write_frame(stream, &build_error_response(&e.to_string())),
            };
            // v4.1: legacy `AUTH <password>` only makes sense in
            // single-password mode. Once the engine has users, force
            // clients onto `AuthUser` so a per-user password can't
            // accidentally be reused as the global one.
            let users_exist = state.engine.read().is_ok_and(|e| !e.users().is_empty());
            if users_exist {
                return write_frame(
                    stream,
                    &build_error_response("RBAC active: use AUTH USER <name> <password>"),
                );
            }
            // Constant-time compare is overkill for a local Docker
            // sidecar — a `==` here is fine in our threat model. If the
            // server has no password configured we still accept AUTH
            // gracefully (Redis-like): any password matches "no
            // password" with a 'no-op' Pong, so clients written for
            // the auth flow keep working against open instances.
            let ok = match &state.password {
                Some(pw) => candidate == pw,
                None => true,
            };
            if ok {
                *role = Some(Role::Admin);
                write_frame(stream, &Frame::pong())
            } else {
                write_frame(stream, &build_error_response("AUTH: wrong password"))
            }
        }
        Op::AuthUser => {
            let (user, pw) = match parse_auth_user(frame) {
                Ok(t) => t,
                Err(e) => return write_frame(stream, &build_error_response(&e.to_string())),
            };
            let verified = state
                .engine
                .read()
                .map_err(|_| std::io::Error::other("engine rwlock poisoned"))?
                .verify_user(user, pw);
            match verified {
                Some(r) => {
                    *role = Some(r);
                    write_frame(stream, &Frame::pong())
                }
                None => write_frame(stream, &build_error_response("AUTH: invalid credentials")),
            }
        }
        Op::Stats => {
            let body = render_stats(state)?;
            write_frame(stream, &build_stats_response(&body))
        }
        Op::Query => handle_query_op(stream, frame, state, *role, in_tx, conn),
        Op::Pong
        | Op::RowDescription
        | Op::DataRow
        | Op::DataRowBatch
        | Op::CommandComplete
        | Op::ErrorResponse
        | Op::StatsResponse => write_frame(
            stream,
            &Frame::error("client → server opcode not accepted on this side"),
        ),
        Op::Error => write_frame(
            stream,
            &Frame::error("clients should not send Error frames"),
        ),
    }
}

/// v7.33 (D) — the native-wire `Op::Query` handler, split out of
/// `dispatch` (it was ~330 of its ~430 lines). Parses the SQL, runs
/// the read fast path / write commit-barrier path, and applies WAL +
/// snapshot + manifest + audit + subscription reconcile. Pure
/// extraction; `dispatch` now just authenticates + routes opcodes.
fn handle_query_op(
    stream: &mut TcpStream,
    frame: &Frame,
    state: &Arc<ServerState>,
    role: Option<Role>,
    in_tx: &mut bool,
    conn: &ConnState,
) -> std::io::Result<()> {
    state.metrics.queries_total.fetch_add(1, Ordering::Relaxed);
    // v5.1: cold-tier preload — checks each pending spec for
    // (table, index) existence and loads on the first hit.
    // No-op once every spec has loaded (Relaxed bool).
    try_lazy_preload_cold(state);
    let sql = match parse_query(frame) {
        Ok(s) => s.to_string(),
        Err(e) => {
            state.metrics.errors_total.fetch_add(1, Ordering::Relaxed);
            return write_frame(stream, &build_error_response(&e.to_string()));
        }
    };
    // v4.33 slow-query log: scoped guard times the entire
    // dispatch (read-path, write-path, every error branch) and
    // emits one JSON line on stderr if elapsed exceeds
    // `SPG_SLOW_QUERY_LOG_MS`. Drop runs on every return below.
    let _slow_log = SlowLogGuard::new(state, &sql, role);
    // v6.1.7 — server-layer intercept for WAIT FOR WAL POSITION.
    // The engine refuses this statement; we read `lag_state`
    // (which the engine has no access to) and poll until the
    // target is reached or the optional timeout fires.
    if sql_looks_like_wait_for(&sql)
        && let Ok(stmt) = spg_sql::parser::parse_statement(&sql)
        && let spg_sql::ast::Statement::WaitForWalPosition { pos, timeout_ms } = stmt
    {
        return handle_wait_for_wal_position(stream, state, pos, timeout_ms);
    }
    // v6.1.8 — server-layer intercept for
    //   SET   effective_wal_level = 'logical' | 'replica'
    //   SHOW  effective_wal_level
    // wal_level is global server state, not a session var,
    // so the engine's pgwire-style session-settings map
    // isn't the right home for it.
    if sql_looks_like_show_wal_level(&sql) {
        return handle_show_wal_level(stream, state);
    }
    if sql_looks_like_set_wal_level(&sql) {
        return handle_set_wal_level(stream, state, &sql);
    }
    // v4.0 fast path: SELECT / SHOW outside an active TX take
    // the engine *read* lock and run in parallel with other
    // readers. WriteRequired drop-through is rare (only if
    // `sql_is_read_only` peek mis-classifies — over-broad
    // matches like a column named "select" don't happen in
    // practice).
    if !*in_tx && sql_is_read_only(&sql) {
        // v4.5: per-query cancellation token. Watchdog
        // thread (if SPG_QUERY_TIMEOUT_MS set) trips the
        // flag after the budget; the engine's row loops
        // poll it at checkpoints and bail.
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let engine = state
            .engine
            .read()
            .map_err(|_| std::io::Error::other("engine rwlock poisoned"))?;
        // v7.37.7 — read session `statement_timeout` GUC (PG semantics)
        // BEFORE spawning the watchdog so a SQL-level
        // `SET statement_timeout = N` on this connection takes effect
        // for the current query. The watchdog picks the tighter of
        // env-var SPG_QUERY_TIMEOUT_MS and session GUC.
        let session_timeout = engine.session_statement_timeout_ms();
        let watchdog = spawn_query_watchdog(state, &cancel_flag, session_timeout);
        let budget = usize::try_from(
            state
                .limits
                .max_query_bytes
                .unwrap_or(DEFAULT_MAX_QUERY_BYTES),
        )
        .unwrap_or(usize::MAX);
        alloc_budget::reset_query_budget(budget, &cancel_flag);
        let result = engine
            .execute_readonly_with_cancel(&sql, spg_engine::CancelToken::from_flag(&cancel_flag));
        alloc_budget::clear_query_budget();
        drop(engine);
        watchdog.cancel();
        if !matches!(&result, Err(EngineError::WriteRequired)) {
            return emit_result(stream, result);
        }
    }
    // v4.1: anything that falls through to the write path
    // requires a role with write privileges. ReadOnly users
    // hit this gate; admin / readwrite proceed. CREATE USER
    // / DROP USER need the stricter Admin role.
    let acting = current_role(role);
    if sql_is_user_mgmt(&sql) {
        if !acting.can_manage_users() {
            return write_frame(
                stream,
                &build_error_response("permission denied: user management requires admin role"),
            );
        }
    } else if !acting.can_write() {
        return write_frame(
            stream,
            &build_error_response("permission denied: write requires admin or readwrite role"),
        );
    }
    // v4.25: intercept BACKUP TO '<path>' [INCREMENTAL SINCE <n>]
    // before passing to the engine. Admin-only — backup writes
    // arbitrary file paths so it lives behind the same gate as
    // user management.
    if let Some(backup_intent) = parse_backup_intent(&sql) {
        if !acting.can_manage_users() {
            return write_frame(
                stream,
                &build_error_response("permission denied: BACKUP requires admin role"),
            );
        }
        return run_backup_command(stream, state, &backup_intent);
    }
    // v5.3.2: intercept CHECKPOINT. Admin-only because it
    // writes the snapshot + manifest + truncates the WAL —
    // same surface as BACKUP / user management.
    if parse_checkpoint_intent(&sql) {
        if !acting.can_manage_users() {
            return write_frame(
                stream,
                &build_error_response("permission denied: CHECKPOINT requires admin role"),
            );
        }
        return run_checkpoint_command(stream, state);
    }
    // v6.7.3: intercept COMPACT COLD SEGMENTS. Engine-level
    // execution would only mutate the catalog in memory;
    // server-side persists each merged segment to
    // `<db>.spg/segments/seg_<merged_id>.spg` + updates
    // `cold_segment_paths` so the next CHECKPOINT writes a
    // manifest that no longer lists the retired sources.
    // Admin-only — same operator-surface as CHECKPOINT.
    if parse_compact_cold_segments_intent(&sql) {
        if !acting.can_manage_users() {
            return write_frame(
                stream,
                &build_error_response(
                    "permission denied: COMPACT COLD SEGMENTS requires admin role",
                ),
            );
        }
        return run_compact_cold_segments_command(stream, state);
    }
    // v4.34: when WAL is on and this is an auto-commit write
    // (no client-driven TX in flight, not a TX-control verb),
    // wrap the engine mutation in an implicit BEGIN..COMMIT.
    // v4.41 replaces the original three-v2-record block with
    // a single v3 `auto_commit_sql` record — same atomicity
    // (one write_all + one fsync), 35→9 header bytes per
    // write. If the WAL append fails, we ROLLBACK the
    // implicit TX — the live in-memory state never sees the
    // half-applied write. Closes the real ENOSPC mid-
    // `write_all` window that v4.30's preflight chaos path
    // couldn't fix on its own (PROD_READY 1.11).
    let needs_wrap = !*in_tx && state.wal.is_some() && !sql_is_tx_control(&sql);
    // v4.30 preflight (chaos path): if SPG_FAIL_WAL_QUOTA_BYTES
    // is set and the block won't fit, reject before any engine
    // mutation so even without the wrap, the in-memory state
    // stays in sync. Skipped when the test deliberately turns
    // it off via SPG_DISABLE_WAL_PREFLIGHT — that path forces
    // the v4.34 rollback to be exercised end-to-end.
    if let Some(quota) = state.chaos.wal_quota_bytes
        && state.wal_path.is_some()
        && !state.chaos.disable_wal_preflight
    {
        // 9.2.0 — where the records end; the file runs on in zeros.
        let cur = state
            .wal
            .as_ref()
            .and_then(|w| w.lock().ok().map(|f| f.end_offset()))
            .unwrap_or(0);
        let needed = if needs_wrap {
            wal_v3_auto_commit_size(&sql)
        } else {
            4 + sql.len() as u64
        };
        if cur.saturating_add(needed) > quota {
            return write_frame(
                stream,
                &build_error_response(&format!(
                    "wal quota exceeded: cur={cur} + {needed} > quota={quota} (SPG_FAIL_WAL_QUOTA_BYTES)"
                )),
            );
        }
    }
    let cancel_flag = Arc::new(AtomicBool::new(false));
    // v7.37.7 — session `statement_timeout` GUC also applies to writes
    // (PG semantics). Read it before spawning the watchdog so a SQL
    // `SET statement_timeout = N` honoured uniformly across read +
    // write paths. RwLock read-borrow is dropped before the wrap path's
    // write leader needs the lock.
    let session_timeout_ms = {
        let engine_guard = state
            .engine
            .read()
            .map_err(|_| std::io::Error::other("engine rwlock poisoned"))?;
        engine_guard.session_statement_timeout_ms()
    };
    // v7.37.15 (r172) — effective synchronous_commit, captured here
    // (read lock, before the write paths below take theirs) for the
    // same reason as `session_timeout_ms`. Both the wrap path (leader
    // group fsync) and the non-wrap path (per-statement append) honour
    // it, matching PG: `SET synchronous_commit = off` commits return
    // before fsync, with the flusher bounding the loss window.
    let sync_commit = session_sync_commit(state);
    let watchdog = spawn_query_watchdog(state, &cancel_flag, session_timeout_ms);
    // v4.42 — split the wrap path from the non-wrap path.
    //
    // **Wrap path** (auto-commit write, WAL on): push the
    // SQL onto the commit-barrier queue and wait on the
    // task's `ack` channel. The first arriving task flips
    // `leader_active` and drives `run_leader_commit_round`
    // (drain → batched fsync → install/rollback), then
    // acks every task in the group. Group of 1 = the
    // pusher is itself the leader and proceeds without
    // any condvar wait — same latency shape as v4.41.1.
    //
    // **Non-wrap path** (TX-control verbs or writes
    // inside an explicit client TX): keep the v4.41.1
    // synchronous flow. These don't fan out, so the
    // commit barrier would only add coordination cost.
    // The legacy v2 WAL framing is the right format here
    // (auto-commit framing assumes there's no client TX
    // in flight, which this branch contradicts).
    let (result, wal_result, snapshot, leader_audited) = if needs_wrap {
        // r178 — shared helper (also used by the pgwire plain-DML
        // path); resolves sync_commit from the session GUC itself.
        let native_lock_deadline = state
            .engine
            .read()
            .ok()
            .and_then(|e| e.session_param("lock_timeout").map(str::to_string))
            .and_then(|v| crate::pgwire::parse_timeout_ms_pub(&v))
            .filter(|&ms| ms > 0)
            .map(|ms| std::time::Instant::now() + std::time::Duration::from_millis(ms));
        let (result, wal_outcome, leader_audited) = commit_queue_execute(
            state,
            Some(conn),
            sql.clone(),
            &cancel_flag,
            native_lock_deadline,
        );
        // Wrap path always has WAL on (see `needs_wrap`
        // gate above), so the wal-off snapshot branch is
        // unreachable here. Auto-commit wraps never leave
        // a TX open, so `*in_tx` would already be false —
        // sync it explicitly anyway against the engine
        // state so a hypothetical engine-internal
        // mismatch can't drift.
        *in_tx = state.engine.read().is_ok_and(|e| e.is_tx_open(conn.tx_id));
        (result, wal_outcome, None, leader_audited)
    } else {
        // 7.38.1 S2.2 — the row-lock wait loop, native edition: a
        // statement that would-blocks retries after the guard drops
        // (the holder needs the engine to COMMIT).
        let mut waits = 0u32;
        let (mut engine, result, pre_image) = loop {
            let mut engine = state
                .engine
                .write()
                .map_err(|_| std::io::Error::other("engine rwlock poisoned"))?;
            let budget = usize::try_from(
                state
                    .limits
                    .max_query_bytes
                    .unwrap_or(DEFAULT_MAX_QUERY_BYTES),
            )
            .unwrap_or(usize::MAX);
            alloc_budget::reset_query_budget(budget, &cancel_flag);
            // 7.38.1 S3.2 (D29 residual, ledger L3) — pre-image for the
            // audit barrier below: with an audit chain configured, this
            // path must be able to say "error ⇒ no effect" like the
            // leader does, and that needs the catalog as it stood
            // before this statement. Cloned only when auditing.
            let pre_image = if state.audit_path.is_some() {
                Some(engine.catalog().clone())
            } else {
                None
            };
            let result = engine.execute_in_with_cancel(
                &sql,
                conn.tx_id,
                spg_engine::CancelToken::from_flag(&cancel_flag),
            );
            alloc_budget::clear_query_budget();
            if matches!(result, Err(spg_engine::EngineError::LockWouldBlock)) {
                drop(engine);
                lock_wait_backoff(waits);
                waits += 1;
                continue;
            }
            break (engine, result, pre_image);
        };
        let _ = &mut engine;
        // 7.38.1 S3.2 — the audit barrier, native edition, INSIDE the
        // guard and BEFORE this statement's WAL byte (mirroring the
        // leader's r1055 ordering). Only the statements that change
        // durable state audit; on this path that is the terminal
        // COMMIT of an explicit tx, or a standalone write. On append
        // failure the pre-image rolls the engine back and the WAL is
        // never touched for THIS statement — an open tx's earlier
        // text lines replay as an uncommitted (discarded) tx — so the
        // client's error truthfully means "nothing happened", and the
        // session stays alive (PG keeps the session on a statement
        // error; the old post-hoc site tore the connection down).
        let mut audit_failure: Option<std::io::Error> = None;
        let audited_here = if state.audit_path.is_some()
            && matches!(
                result,
                Ok(QueryResult::CommandOk {
                    modified_catalog: true,
                    ..
                })
            ) {
            match append_audit(state, &sql) {
                Ok(()) => true,
                Err(e) => {
                    if let Some(pre) = pre_image {
                        engine.replace_catalog(pre);
                    }
                    audit_failure = Some(e);
                    false
                }
            }
        } else {
            false
        };
        if let Some(e) = audit_failure {
            *in_tx = engine.is_tx_open(conn.tx_id);
            drop(engine);
            watchdog.cancel();
            write_frame(
                stream,
                &build_error_response(&format!("audit append failed: {e}")),
            )?;
            return Ok(());
        }
        // r178 — RETURNING DML answers Rows, not CommandOk; inside an
        // explicit tx those must reach the WAL too (the pre-r178 gate
        // silently dropped them from replay).
        let was_command_ok = matches!(result, Ok(QueryResult::CommandOk { .. }))
            || (matches!(result, Ok(QueryResult::Rows { .. })) && rows_are_logged(&sql));
        let wal_result = if was_command_ok && state.wal.is_some() {
            // `sync_commit` was captured before this branch took the
            // engine write lock — `append_wal` can't read the session
            // GUC itself here without self-deadlocking on the RwLock.
            //
            // v7.39 (round 177) — PG fsyncs only at COMMIT points: a
            // statement that leaves the engine inside an open
            // transaction appends without fsync; the COMMIT (which
            // leaves the tx) fsyncs once for the whole tx.
            //
            // v7.39 (round 304, V38) — the witness is THIS path's slot.
            // The native protocol runs every statement on IMPLICIT_TX,
            // so that is its transaction. `in_transaction()` is true
            // whenever ANY connection holds one, which made an
            // autocommit write here skip its fsync — and get acked —
            // because some pgwire/mysql connection had a transaction
            // open. Same defect proven on the pgwire path this round.
            //
            // 9.2.0 — this connection's slot, and its session's records;
            // see `native_conn`.
            crate::wal_session::log_native_statement(state, &engine, conn, &sql, sync_commit)
        } else {
            Ok(())
        };
        *in_tx = engine.is_tx_open(conn.tx_id);
        let snapshot = if state.db_path.is_some() && state.wal.is_none() {
            match &result {
                Ok(QueryResult::CommandOk {
                    modified_catalog: true,
                    ..
                }) => Some(engine.snapshot()),
                // r182 — RETURNING DML answers Rows; in no-WAL
                // snapshot mode it must capture a snapshot too or the
                // acked write vanishes on restart (last member of the
                // r178/r180 CommandOk-only gate family). In-tx
                // statements skip: the base catalog only moves at
                // COMMIT, and an uncommitted tx must not persist.
                Ok(QueryResult::Rows { .. })
                    if sql_is_dmlish(&sql) && !engine.is_tx_open(conn.tx_id) =>
                {
                    Some(engine.snapshot())
                }
                _ => None,
            }
        } else {
            None
        };
        drop(engine);
        (result, wal_result, snapshot, audited_here)
    };
    watchdog.cancel();
    // Snapshot the catalog first; an audit entry that survives a
    // partial flush would be inconsistent.
    if let (Some(bytes), Some(path)) = (snapshot.as_ref(), state.db_path.as_deref())
        && let Err(e) = write_atomic(path, bytes)
    {
        let _ = write_frame(
            stream,
            &build_error_response(&format!("snapshot write failed: {e}")),
        );
        return Err(e);
    }
    // v5.3.1 — sidecar manifest write. Best-effort: a
    // manifest failure here doesn't kill the snapshot (the
    // WAL is still the durability surface; legacy SPG_PRELOAD
    // _COLD_SEGMENT keeps working when the manifest is
    // missing). Only fires when a snapshot was actually
    // written (no-WAL mode `modified_catalog: true`).
    if let (Some(bytes), Some(path)) = (snapshot.as_ref(), state.db_path.as_deref()) {
        let paths_snapshot = state
            .cold_segment_paths
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let wal_len = state
            .wal_path
            .as_deref()
            .and_then(|p| fs::metadata(p).ok())
            .map_or(0, |m| m.len());
        write_manifest_alongside(path, bytes, &paths_snapshot, wal_len);
    }
    if let Err(e) = wal_result {
        let _ = write_frame(
            stream,
            &build_error_response(&format!("WAL append failed: {e}")),
        );
        return Err(e);
    }
    // Audit-log only when the committed state actually changed AND
    // an audit path is configured. v3.4.0 fix: previously the
    // in-memory AuditLog grew every write even without an audit
    // file (the SQL text was cloned into the log forever), so a
    // long-running server with no audit configured still leaked
    // a few MB per 10K writes.
    // r1055 (D29) — the wrap path's audit now happens inside the
    // leader, BEFORE any WAL byte; this post-hoc site remains only
    // for the non-wrap branch (explicit-TX writes / no-WAL mode),
    // whose ordering is examined in its own round (ledger note).
    if !leader_audited
        && state.audit_path.is_some()
        && matches!(
            result,
            Ok(QueryResult::CommandOk {
                modified_catalog: true,
                ..
            })
        )
        && let Err(e) = append_audit(state, &sql)
    {
        let _ = write_frame(
            stream,
            &build_error_response(&format!("audit append failed: {e}")),
        );
        return Err(e);
    }
    // v6.1.4 — CREATE / DROP SUBSCRIPTION flips
    // `modified_catalog: true`. Reconcile picks up the
    // change and spawns / tears down the corresponding
    // worker thread. Idempotent + cheap when the catalog
    // change wasn't subscription-related.
    if matches!(
        result,
        Ok(QueryResult::CommandOk {
            modified_catalog: true,
            ..
        })
    ) {
        reconcile_subscriptions(state);
    }
    emit_result(stream, result)
}

/// v6.5.3 — public alias so the pgwire crate can append audit
/// entries on catalog-mutating statements.
pub(crate) fn append_audit_pub(state: &ServerState, sql: &str) -> std::io::Result<()> {
    append_audit(state, sql)
}

/// r1055 (7.38 S3.4) — audit-append fault injection: the K-th audit
/// append (1-based, process-wide) fails once with EIO. Same family
/// and same env-knob shape as `SPG_FAIL_FSYNC_AT`; registered in
/// xtests/sigil/test-mode-gucs.md. The contract under test is
/// ack ⇒ durable-and-audited: the statement must ERROR to the client
/// (main.rs already refuses on append failure) and the chain must
/// verify clean after restart.
fn audit_fault_fires() -> bool {
    use std::sync::atomic::{AtomicU64, Ordering};
    static AUDIT_APPENDS: AtomicU64 = AtomicU64::new(0);
    static FAIL_AT: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    let fail_at = FAIL_AT.get_or_init(|| {
        env::var("SPG_FAIL_AUDIT_AT")
            .ok()
            .and_then(|v| v.parse().ok())
    });
    match fail_at {
        Some(k) => AUDIT_APPENDS.fetch_add(1, Ordering::Relaxed) + 1 == *k,
        None => false,
    }
}

fn append_audit(state: &ServerState, sql: &str) -> std::io::Result<()> {
    if audit_fault_fires() {
        return Err(std::io::Error::other(
            "SPG_FAIL_AUDIT_AT injection: audit append refused",
        ));
    }
    let ts_ms = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis()),
    )
    .unwrap_or(u64::MAX);
    let mut log = state
        .audit_log
        .lock()
        .map_err(|_| std::io::Error::other("audit mutex poisoned"))?;
    log.append(sql.to_string(), ts_ms);
    if let Some(path) = state.audit_path.as_deref() {
        let mut entry_bytes = Vec::new();
        log.encode_entry_to(log.len() - 1, &mut entry_bytes);
        let mut f = OpenOptions::new().append(true).open(path)?;
        f.write_all(&entry_bytes)?;
    }
    Ok(())
}

/// Write `data` to `path` atomically: write to a sibling tmp file then
/// `rename` over the target. `rename` is atomic on POSIX.
/// Wall clock impl injected into the engine. Microseconds since the
/// Unix epoch; clamps to `i64::MAX` for far-future system clocks.
pub(crate) fn wall_clock_micros() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX))
}

/// v4.1: when the engine has no users yet and `SPG_ADMIN_PASSWORD`
/// is set in the environment, create an admin so a fresh
/// docker-compose deployment has someone who can manage further
/// users. Once an admin exists in the snapshot, changing the env
/// var has no effect on restart (use SQL to rotate passwords).
/// Default username is "admin"; override with `SPG_ADMIN_USER`.
fn bootstrap_admin_from_env(
    engine: &mut Engine,
    db_path: Option<&Path>,
    folded_to: Option<u64>,
    cold_segment_paths: &BTreeMap<u32, PathBuf>,
) -> std::io::Result<()> {
    if !engine.users().is_empty() {
        return Ok(());
    }
    // v7.13.0 (C2/C3/C4, mailrs round-5): the official PG image
    // bootstraps via POSTGRES_USER / POSTGRES_PASSWORD /
    // POSTGRES_DB env vars. SPG is single-database (POSTGRES_DB
    // has no on-disk effect — every connection sees the same
    // single catalog) but we accept and log it so docker-compose
    // files port over verbatim.
    let pg_user = env::var("POSTGRES_USER").ok().filter(|s| !s.is_empty());
    let pg_pass = env::var("POSTGRES_PASSWORD").ok().filter(|s| !s.is_empty());
    if let Some(db) = env::var("POSTGRES_DB").ok().filter(|s| !s.is_empty()) {
        eprintln!(
            "spg-server: POSTGRES_DB={db:?} accepted — SPG is single-database, \
             every connection sees the same catalog"
        );
    }
    let (pw, user) = match (
        env::var("SPG_ADMIN_PASSWORD")
            .ok()
            .filter(|s| !s.is_empty()),
        pg_pass,
    ) {
        (Some(spg_pw), _) => {
            let user = env::var("SPG_ADMIN_USER")
                .ok()
                .filter(|s| !s.is_empty())
                .or(pg_user)
                .unwrap_or_else(|| "admin".to_string());
            (spg_pw, user)
        }
        (None, Some(pg_pw)) => {
            let user = pg_user.unwrap_or_else(|| "postgres".to_string());
            (pg_pw, user)
        }
        (None, None) => return Ok(()),
    };
    let salt = random_salt()?;
    engine
        .create_user(&user, &pw, Role::Admin, salt)
        .map_err(|e| std::io::Error::other(format!("bootstrap admin {user:?}: {e}")))?;
    eprintln!("spg-server: bootstrapped admin user {user:?} from env");
    // Persist immediately so the bootstrap survives without waiting
    // for the first successful DDL/DML to trigger a snapshot.
    // 9.2.0 — only when the engine pairs with a known point of the WAL;
    // a follower's does not (its primary's open transactions), and it
    // bootstraps the admin again at its next start.
    if let (Some(p), Some(wal_baseline)) = (db_path, folded_to) {
        let snapshot = engine.snapshot();
        if let Err(e) = write_atomic(p, &snapshot) {
            eprintln!("spg-server: warning — failed to persist bootstrap admin: {e}");
        } else {
            // v5.3.1 — sidecar manifest. Best-effort.
            //
            // 9.2.0 — this runs after the WAL was replayed, so the
            // snapshot holds what the WAL does up to where recovery read:
            // that is the baseline. It was written as 0 (while this
            // comment said "current WAL length"), and the next start
            // replayed the whole log on top of rows the snapshot already
            // had (measured: `1` came back `1 1`). And the segments the
            // manifest listed are still the database's; an empty
            // registry dropped them.
            write_manifest_alongside(p, &snapshot, cold_segment_paths, wal_baseline);
        }
    }
    Ok(())
}

/// v4.33 slow-query log scope. Records the dispatch start `Instant`
/// at construction and, on `Drop`, emits one JSON line to stderr if
/// elapsed exceeds the configured `SPG_SLOW_QUERY_LOG_MS` threshold.
/// Threshold = `None` makes Drop a no-op (zero-cost when the env var
/// isn't set). Field naming intentionally matches the existing
/// `SPG_LOG_FORMAT=json` pipeline so both event streams ingest the
/// same way.
struct SlowLogGuard<'a> {
    threshold_us: Option<u64>,
    sql: &'a str,
    role: Option<Role>,
    start: Instant,
}

impl<'a> SlowLogGuard<'a> {
    fn new(state: &ServerState, sql: &'a str, role: Option<Role>) -> Self {
        Self {
            threshold_us: state
                .limits
                .slow_query_log_ms
                .map(|ms| ms.saturating_mul(1000)),
            sql,
            role,
            start: Instant::now(),
        }
    }
}

impl Drop for SlowLogGuard<'_> {
    fn drop(&mut self) {
        let Some(threshold_us) = self.threshold_us else {
            return;
        };
        let elapsed_us = u64::try_from(self.start.elapsed().as_micros()).unwrap_or(u64::MAX);
        if elapsed_us < threshold_us {
            return;
        }
        let mut sql_escaped = String::with_capacity(self.sql.len() + 16);
        json_escape_into(self.sql, &mut sql_escaped);
        let role_str = self.role.map_or("unauth", Role::as_str);
        eprintln!(
            r#"{{"event":"slow_query","sql":"{sql_escaped}","elapsed_us":{elapsed_us},"role":"{role_str}","threshold_us":{threshold_us}}}"#
        );
    }
}

/// Minimal JSON string escaper for the slow-query log line. Handles
/// the seven escapes JSON requires (\\, \", \b, \f, \n, \r, \t) and
/// emits `\u00XX` for the remaining control bytes. UTF-8 sequences
/// pass through verbatim — JSON strings allow raw multibyte UTF-8.
fn json_escape_into(s: &str, out: &mut String) {
    use std::fmt::Write as _;
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
}

/// v4.5: per-query watchdog. Reads `state.limits.query_timeout_ms`;
/// when set, spawns a thread that sleeps the budget then flips
/// `cancel_flag`. `Watchdog::cancel` is idempotent — call it once
/// the query completes so the watchdog thread sees no work and the
/// next query gets a fresh budget.
struct Watchdog {
    /// Shared with both this struct and the watchdog thread. Setting
    /// it stops the timer's sleep loop without needing to join.
    completed: Arc<AtomicBool>,
}

impl Watchdog {
    fn cancel(&self) {
        self.completed.store(true, Ordering::Release);
    }
}

fn spawn_query_watchdog(
    state: &ServerState,
    cancel_flag: &Arc<AtomicBool>,
    session_timeout_ms: Option<u64>,
) -> Watchdog {
    let completed = Arc::new(AtomicBool::new(false));
    // v6.10.1 — pick the tighter of `query_timeout_ms` and
    // `max_query_ns` (converted to a Duration). `None` from one
    // side defers to the other; both `None` → no budget.
    let timeout_dur = state
        .limits
        .query_timeout_ms
        .map(std::time::Duration::from_millis);
    let cpu_dur = state
        .limits
        .max_query_ns
        .map(std::time::Duration::from_nanos);
    // v7.37.7 — session `SET statement_timeout = N` is the third input.
    // The session-set value (in ms) is read by the caller via
    // `Engine::session_statement_timeout_ms()` and passed in here so a
    // SQL-level GUC change takes effect for the very next statement on
    // the same connection. PG semantics: per-session GUC + cluster
    // (env-var) bound, the tighter wins.
    let session_dur = session_timeout_ms.map(std::time::Duration::from_millis);
    let total = [timeout_dur, cpu_dur, session_dur]
        .into_iter()
        .flatten()
        .min();
    let Some(total) = total else {
        return Watchdog { completed };
    };
    let cancel_flag = Arc::clone(cancel_flag);
    let completed_for_thread = Arc::clone(&completed);
    thread::spawn(move || {
        // Sleep in short slices so a finished query reclaims the
        // watchdog quickly (avoids piling up parked threads when
        // the budget is high but queries are usually fast). v6.10.1
        // shortens the slice to 100µs ceiling so sub-ms budgets
        // (via SPG_MAX_QUERY_NS) fire on time.
        let slice = (total / 50).max(std::time::Duration::from_micros(100));
        let start = std::time::Instant::now();
        while start.elapsed() < total {
            if completed_for_thread.load(Ordering::Acquire) {
                return;
            }
            thread::sleep(slice);
        }
        cancel_flag.store(true, Ordering::Release);
    });
    Watchdog { completed }
}

/// 16 cryptographically random bytes from the OS via /dev/urandom.
/// Used as per-user salt for password hashing. Falls back to error
/// if /dev/urandom is unreadable — better fail loudly at startup
/// than silently degrade salt randomness.
fn random_salt() -> std::io::Result<[u8; 16]> {
    let mut buf = [0u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut buf)?;
    Ok(buf)
}

/// Salt source for the engine. Engine's `SaltFn` is infallible; if
/// /dev/urandom is unreadable we panic — running without a working
/// kernel RNG is an environmental failure, not a recoverable
/// condition. spg-server's startup already eats the same panic
/// surface for any other OS-level resource gap.
fn urandom_salt_or_panic() -> [u8; 16] {
    random_salt().expect("/dev/urandom unreadable — refusing to create users without entropy")
}

fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let pid = process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let tmp = dir.join(format!(".spg-tmp-{pid}-{nanos}"));
    // v7.39 (round 147, durable-rename audit) — fsync the tmp bytes before
    // the rename and the directory entry after it, so a power loss cannot
    // leave the final name pointing at unflushed (empty / torn) content or
    // lose the rename itself. Mirrors the embedded snapshot path and PG's
    // durable_rename.
    {
        let mut f = File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    fsync_dir(dir);
    Ok(())
}

/// v7.39 (round 147, durable-rename audit) — fsync a directory so a
/// just-renamed entry survives power loss. `std::fs::rename` makes the new
/// name visible to this process but does not flush the directory inode.
/// Best-effort (matches the embedded twin): an unreadable dir is not fatal.
pub(crate) fn fsync_dir(dir: &Path) {
    if let Ok(f) = File::open(dir) {
        let _ = f.sync_all();
    }
}

/// v5.3.1 — write a `CatalogManifest` for `db_path` alongside the
/// snapshot. Called after every successful `write_atomic` of a
/// snapshot. Best-effort: a manifest write failure surfaces as a
/// stderr log but does NOT fail the snapshot — the WAL is still the
/// primary durability surface in v5.3.x, and a missing manifest
/// only loses the boot-time optimisation (legacy
/// `SPG_PRELOAD_COLD_SEGMENT` keeps working).
///
/// `wal_baseline_offset` is the byte offset in the WAL where future
/// replay should start. In v5.3.1 every snapshot write captures the
/// current WAL file length; v5.3.2 wires this into the replay-skip
/// path so 100M boot stays under 60 s.
pub(crate) fn write_manifest_alongside(
    db_path: &Path,
    snapshot_bytes: &[u8],
    cold_segment_paths: &BTreeMap<u32, PathBuf>,
    wal_baseline_offset: u64,
) {
    if let Err(e) = try_write_manifest(
        db_path,
        snapshot_bytes,
        cold_segment_paths,
        wal_baseline_offset,
    ) {
        eprintln!(
            "spg-server: manifest write for {} failed: {e}",
            db_path.display()
        );
    }
}

/// 9.2.0 — [`write_manifest_alongside`] for a caller whose correctness
/// depends on the manifest landing: the checkpoint.
pub(crate) fn try_write_manifest(
    db_path: &Path,
    snapshot_bytes: &[u8],
    cold_segment_paths: &BTreeMap<u32, PathBuf>,
    wal_baseline_offset: u64,
) -> std::io::Result<()> {
    let mp = manifest::manifest_path(db_path);
    if let Some(dir) = mp.parent() {
        fs::create_dir_all(dir)?;
    }
    let cold_segments: Vec<manifest::ColdSegmentEntry> = cold_segment_paths
        .iter()
        .filter_map(|(&segment_id, path)| match fs::read(path) {
            Ok(bytes) => Some(manifest::ColdSegmentEntry {
                segment_id,
                path: path.clone(),
                crc32: spg_crypto::crc32::crc32(&bytes),
            }),
            Err(e) => {
                eprintln!(
                    "spg-server: manifest skip segment {segment_id}: read {} failed: {e}",
                    path.display()
                );
                None
            }
        })
        .collect();
    let m = manifest::CatalogManifest {
        catalog_crc32: spg_crypto::crc32::crc32(snapshot_bytes),
        cold_segments,
        wal_baseline_offset,
    };
    write_atomic(&mp, &m.serialize())
}

/// v5.3.1 — boot-side manifest read. Called after the snapshot has
/// been restored into `engine` but before WAL replay. If the
/// manifest is present and its `catalog_crc32` matches a fresh
/// CRC32 over `snapshot_bytes`, every recorded cold segment is
/// loaded into the engine catalog and the `segment_id` → path map is
/// populated on the in-flight `cold_segment_paths`. Returns the
/// `wal_baseline_offset` the WAL replay should start from (or 0
/// when no usable manifest exists). Mismatches and parse errors
/// surface as stderr warnings; in every error path the legacy
/// "no manifest, replay from 0" behaviour wins.
fn load_manifest_and_preload_cold(
    engine: &mut Engine,
    db_path: &Path,
    snapshot_bytes: &[u8],
    cold_segment_paths: &mut BTreeMap<u32, PathBuf>,
) -> u64 {
    let mp = manifest::manifest_path(db_path);
    if !mp.exists() {
        return 0;
    }
    let bytes = match fs::read(&mp) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("spg-server: manifest read {} failed: {e}", mp.display());
            return 0;
        }
    };
    let m = match manifest::CatalogManifest::deserialize(&bytes) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("spg-server: manifest {} rejected: {e}", mp.display());
            return 0;
        }
    };
    let snapshot_crc = spg_crypto::crc32::crc32(snapshot_bytes);
    if snapshot_crc != m.catalog_crc32 {
        eprintln!(
            "spg-server: manifest {} catalog CRC mismatch (expected={:#010x}, file={:#010x}); \
             falling back to WAL-only replay",
            mp.display(),
            m.catalog_crc32,
            snapshot_crc,
        );
        return 0;
    }
    let mut cat = engine.catalog().clone();
    let mut loaded: usize = 0;
    let mut skipped: usize = 0;
    // v6.7.6 — parallel prefetch. Read every segment file off disk
    // in a `SPG_PREFETCH_WORKERS`-wide thread pool before the
    // sequential CRC + register loop runs.
    let paths_to_read: Vec<(u32, PathBuf)> = m
        .cold_segments
        .iter()
        .map(|e| (e.segment_id, e.path.clone()))
        .collect();
    let workers = prefetch::worker_count_from_env();
    let prefetched = prefetch::parallel_read_segments(&paths_to_read, workers, None);
    let read_map: std::collections::BTreeMap<u32, std::io::Result<Vec<u8>>> =
        prefetched.into_iter().collect();
    let mut prefetch_hits: u64 = 0;
    for entry in &m.cold_segments {
        let bytes_result = read_map
            .get(&entry.segment_id)
            .map(|r| match r {
                Ok(b) => Ok(b.clone()),
                Err(e) => Err(std::io::Error::new(e.kind(), e.to_string())),
            })
            .unwrap_or_else(|| {
                Err(std::io::Error::other(format!(
                    "no prefetch result for segment {}",
                    entry.segment_id
                )))
            });
        match bytes_result {
            Ok(seg_bytes) => {
                let computed = spg_crypto::crc32::crc32(&seg_bytes);
                if computed != entry.crc32 {
                    eprintln!(
                        "spg-server: manifest skip segment {}: CRC mismatch ({} != {})",
                        entry.segment_id, computed, entry.crc32
                    );
                    skipped += 1;
                    continue;
                }
                // v6.7.3 — load at the manifest-baked id so a
                // tombstoned-but-not-yet-orphan-GC'd source
                // segment doesn't shift the surviving ids; the
                // BTree-index `RowLocator::Cold { segment_id }`
                // baked into the catalog snapshot must continue
                // to resolve byte-identically across the bounce.
                match cat.load_segment_bytes_at(entry.segment_id, seg_bytes) {
                    Ok(()) => {
                        cold_segment_paths.insert(entry.segment_id, entry.path.clone());
                        loaded += 1;
                        prefetch_hits += 1;
                    }
                    Err(e) => {
                        eprintln!(
                            "spg-server: manifest segment {} load failed: {e}",
                            entry.segment_id
                        );
                        skipped += 1;
                    }
                }
            }
            Err(e) => {
                eprintln!(
                    "spg-server: manifest skip segment {}: read {} failed: {e}",
                    entry.segment_id,
                    entry.path.display()
                );
                skipped += 1;
            }
        }
    }
    engine.replace_catalog(cat);
    // Stash on a thread-local so the post-boot `state.metrics`
    // can claim the counter once ServerState is built.
    PREFETCH_HITS_BOOT.with(|cell| cell.set(prefetch_hits));
    eprintln!(
        "spg-server: manifest {} loaded {loaded} cold segment(s), skipped {skipped}; wal_baseline_offset={}",
        mp.display(),
        m.wal_baseline_offset,
    );
    m.wal_baseline_offset
}

/// v7.39 (parallel-agg P0) — std-side ParallelRunner: scoped threads,
/// one per shard. Shard counts are small (<= 8) and gated to scans of
/// 100k+ rows, so per-query spawn cost (~10-20 us/thread) is noise
/// next to the scan itself; a pooled runner is a P3 refinement.
struct ScopedThreadRunner;

impl spg_engine::ParallelRunner for ScopedThreadRunner {
    fn run_shards(
        &self,
        n: usize,
        f: &(dyn Fn(usize) -> Box<dyn core::any::Any + Send> + Sync),
    ) -> Vec<Box<dyn core::any::Any + Send>> {
        std::thread::scope(|s| {
            let handles: Vec<_> = (0..n).map(|i| s.spawn(move || f(i))).collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("shard panicked"))
                .collect()
        })
    }
}
