//! Server admin command handlers — STATS render, BACKUP, CHECKPOINT,
//! and COMPACT COLD SEGMENTS. Lifted out of `main.rs` (server file
//! split); re-exported at the crate root via `pub(crate) use commands::*`
//! so the dispatch call sites are unchanged.

use std::net::TcpStream;
use std::path::Path;
use std::sync::Arc;

use spg_wire::{build_command_complete, build_error_response};

use crate::wire::write_frame;
use crate::{ServerState, backup, write_atomic, write_manifest_alongside};

pub(crate) mod checkpoint_file;
mod cold_files;
pub(crate) use cold_files::*;

/// Render a `key=value`-per-line summary of server state for the Stats opcode.
/// Acquires the engine and audit locks; intentionally cheap (no per-table
/// row walk beyond `row_count()`).
pub(crate) fn render_stats(state: &ServerState) -> std::io::Result<String> {
    use std::fmt::Write as _;
    let engine =
        crate::handles::read(state).map_err(|_| std::io::Error::other("engine rwlock poisoned"))?;
    let audit = state
        .audit_log
        .lock()
        .map_err(|_| std::io::Error::other("audit mutex poisoned"))?;
    let catalog = engine.catalog();

    let mut out = String::new();
    writeln!(out, "spg_version={}", env!("CARGO_PKG_VERSION")).unwrap();
    writeln!(out, "tables={}", catalog.table_count()).unwrap();
    for i in 0..catalog.table_count() {
        // The catalog doesn't currently expose iteration directly; walk via
        // table name lookup via successive name(). It does have `.get()` but
        // not an iterator API. For v1.0 we ship the simplest stats.
        // Catalog has private `tables` field — use `get_*` on names…
        // Actually we have no name iterator. Skip per-table breakdown; emit
        // total row count instead.
        let _ = i; // suppress unused; placeholder until catalog grows iter.
    }
    // Total rows: walk via the public API. There is no rows-iterator on
    // Catalog yet; for v1.0 stats we report total table count and audit /
    // wal facts. Per-table row counts will require a Catalog::table_names()
    // addition — left for v1.1.
    writeln!(out, "in_transaction={}", engine.in_transaction()).unwrap();
    writeln!(out, "audit_entries={}", audit.len()).unwrap();
    writeln!(
        out,
        "db_path={}",
        state
            .db_path
            .as_deref()
            .map_or("<in-memory>".to_string(), |p| p.display().to_string())
    )
    .unwrap();
    writeln!(
        out,
        "audit_path={}",
        state
            .audit_path
            .as_deref()
            .map_or("<disabled>".to_string(), |p| p.display().to_string())
    )
    .unwrap();
    writeln!(
        out,
        "wal_path={}",
        state
            .wal_path
            .as_deref()
            .map_or("<disabled>".to_string(), |p| p.display().to_string())
    )
    .unwrap();
    // v7.38.2 (R2 S3.1) — the always-on perf counters, queryable over
    // the native STATS op so a bench window can snapshot them without
    // env-gated traces (which go silent exactly when fsync is off).
    {
        use std::sync::atomic::Ordering::Relaxed;
        let (appends, fsyncs) = crate::wal::wal_counters();
        writeln!(out, "wal_appends={appends}").unwrap();
        writeln!(out, "wal_fsyncs={fsyncs}").unwrap();
        writeln!(
            out,
            "lock_wait_retries={}",
            crate::LOCK_WAIT_RETRIES.load(Relaxed)
        )
        .unwrap();
        writeln!(
            out,
            "lock_wait_sleep_us={}",
            crate::LOCK_WAIT_SLEEP_US.load(Relaxed)
        )
        .unwrap();
    }
    Ok(out)
}

/// v4.25: parse `BACKUP TO '<path>'` and
/// `BACKUP TO '<path>' INCREMENTAL SINCE <n>` from the raw SQL
/// text. Returns None if the statement isn't a backup. Preserves
/// the path's original case (the lowercased form is only used to recognise keywords).
pub(crate) fn parse_backup_intent(sql: &str) -> Option<BackupIntent> {
    let trimmed = spg_sql::tx_control::statement_text(sql)
        .trim()
        .trim_end_matches(';')
        .trim();
    let lower = trimmed.to_ascii_lowercase();
    let after_prefix = lower
        .strip_prefix("backup ")?
        .trim_start()
        .strip_prefix("to ")?
        .trim_start();
    let prefix_consumed = lower.len() - after_prefix.len();
    if !trimmed[prefix_consumed..].starts_with('\'') {
        return None;
    }
    let after_open = &trimmed[prefix_consumed + 1..];
    let close = after_open.find('\'')?;
    let path = after_open[..close].to_string();
    let tail = after_open[close + 1..].trim().to_ascii_lowercase();
    if tail.is_empty() {
        return Some(BackupIntent::Full { path });
    }
    let since_str = tail
        .strip_prefix("incremental ")?
        .trim_start()
        .strip_prefix("since ")?
        .trim_start();
    let since: u64 = since_str.parse().ok()?;
    Some(BackupIntent::Incremental { path, since })
}

#[derive(Debug)]
pub(crate) enum BackupIntent {
    Full { path: String },
    Incremental { path: String, since: u64 },
}

/// v5.3.2: parse the `CHECKPOINT` keyword. No arguments, no
/// variations — the SQL form is intentionally minimal because the
/// operation always means the same thing: snapshot the engine,
/// write the manifest, truncate the WAL.
pub(crate) fn parse_checkpoint_intent(sql: &str) -> bool {
    let trimmed = spg_sql::tx_control::statement_text(sql)
        .trim()
        .trim_end_matches(';')
        .trim();
    trimmed.eq_ignore_ascii_case("checkpoint")
}

/// v5.3.2 — `CHECKPOINT` handler. Writes a fresh snapshot to
/// `db_path`, an updated manifest to the sibling
/// `<db>.spg/manifest.v10`, and truncates the WAL file to 0 bytes.
/// The next boot loads the manifest, preloads every cold segment,
/// and starts WAL replay from byte 0 (which is now empty until the next post-checkpoint write).
///
/// Single-fsync semantics: snapshot → manifest → WAL truncate is a
/// strict order. A crash between any two of those leaves the
/// system in a state the boot path can detect (snapshot CRC vs
/// manifest's `catalog_crc32`) and falls back to legacy
/// snapshot+WAL-from-0 replay. v5.3.x intentionally doesn't add a
/// CHECKPOINT WAL record; v5.4 manifest-with-WAL-coordination is a separate trigger.
pub(crate) fn run_checkpoint_command(
    stream: &mut TcpStream,
    state: &ServerState,
) -> std::io::Result<()> {
    match perform_checkpoint(state) {
        Ok(()) => write_frame(stream, &build_command_complete(0)),
        Err(msg) => write_frame(stream, &build_error_response(&msg)),
    }
}

/// PostgreSQL's refusal of a role without `pg_checkpoint`'s privileges.
pub(crate) const CHECKPOINT_DENIED: &str = "permission denied to execute CHECKPOINT command\n\
     DETAIL:  Only roles with privileges of the \"pg_checkpoint\" role may execute this command.";

/// The SQLSTATE for a checkpoint's error `msg`.
pub(crate) fn checkpoint_sqlstate(msg: &str) -> &'static str {
    if msg == CHECKPOINT_DENIED {
        "42501"
    } else {
        "25001"
    }
}

/// The checkpoint itself, with no protocol attached, so every host that
/// meets `CHECKPOINT` performs it rather than passing it on as a no-op.
///
/// # Errors
/// The sentence to report, already worded for the operator.
pub(crate) fn perform_checkpoint(state: &ServerState) -> Result<(), String> {
    let Some(db_path) = state.db_path.as_deref() else {
        return Err("CHECKPOINT requires a db_path (server started without one)".into());
    };
    // a follower's log holds what its engine does only between two frames
    let followed = crate::replication::follow_log::section();
    // The engine write lock is held from the snapshot to the truncate.
    // 9.2.0 — every WAL record is written under this lock, so holding it
    // is what keeps a record written after the snapshot from being cut
    // with the old log. It used to be released right after the snapshot.
    let engine =
        crate::handles::write(state).map_err(|_| String::from("engine rwlock poisoned"))?;
    if !engine.may_checkpoint() {
        return Err(String::from(CHECKPOINT_DENIED));
    }
    // an open transaction does not fail the checkpoint (`BEGIN; CHECKPOINT;
    // COMMIT;` succeeds on PostgreSQL), but with a WAL it does nothing then:
    // its records cannot be cut from the log, and a new snapshot over the
    // uncut log would replay committed rows twice on recovery
    if state.wal.is_some() && engine.in_transaction() {
        return Ok(());
    }
    save_segments(state, engine.catalog(), db_path)
        .map_err(|e| format!("CHECKPOINT cold segment write failed: {e}"))?;
    let snapshot_bytes = engine.snapshot();
    let counters = engine.control_counters();
    let cold_paths = state
        .cold_segment_paths
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    let (Some(wal_mutex), Some(wal_path)) = (state.wal.as_ref(), state.wal_path.as_deref()) else {
        write_atomic(db_path, &snapshot_bytes)
            .map_err(|e| format!("CHECKPOINT snapshot write failed: {e}"))?;
        write_manifest_alongside(db_path, &snapshot_bytes, &cold_paths, 0);
        crate::control::note_checkpoint(counters);
        return Ok(());
    };
    // 9.2.0 — the WAL is replaced, not truncated, and every step leaves
    // a snapshot and a WAL that recover to the same state:
    //
    //   1. the manifest pairs the NEW snapshot with none of the current
    //      file (baseline = its length). Crash now: the manifest does not
    //      match the old snapshot, and recovery replays the whole old file
    //      on the old snapshot, as it always did.
    //   2. the snapshot. Crash now: the manifest matches and says to skip
    //      the whole old file, which the snapshot already holds.
    //   3. a new file, starting at the LSN the old one ends at, renamed
    //      over it. Crash now: the baseline is past the new file's end, and
    //      recovery replays the new file from its start (it holds no
    //      record yet) and rewrites the manifest.
    //   4. the manifest pairs the snapshot with the new file from its start.
    //
    // The two WAL locks are taken in the order `wal_flush_to` takes them;
    // the engine lock keeps statements out, the WAL mutex the flusher's durability markers.
    let mut durable = state
        .wal_durable
        .lock()
        .map_err(|_| String::from("WAL flush mutex poisoned"))?;
    let mut wal = wal_mutex
        .lock()
        .map_err(|_| String::from("WAL mutex poisoned"))?;
    let crash = |step| crash_here(state, step);
    let (snap, cold) = (&snapshot_bytes, &cold_paths);
    let new_file = crate::replication::follow_sessions::NewFile::behind(state, &wal);
    let start = |wal: &mut _, path: &_, origin| new_file.start(wal, path, origin);
    checkpoint_file::snapshot_and_new_file(db_path, wal_path, &mut wal, snap, cold, start, crash)?;
    crate::control::note_checkpoint(counters);
    *state
        .wal_sync_clone
        .write()
        .map_err(|_| String::from("WAL sync handle poisoned"))? =
        wal.file().try_clone().ok().map(Arc::new);
    // Everything before the new file is in the snapshot, which is on disk
    // — for commits waiting on an fsync and for the async-commit flusher,
    // which would otherwise mark the new file durable for nothing.
    *durable = wal.origin();
    state
        .metrics
        .last_durable_wal_offset
        .fetch_max(wal.origin(), std::sync::atomic::Ordering::Relaxed);
    checkpoint_file::head_new_file(
        &state.wal_poisoned,
        || crate::try_write_manifest(db_path, snap, cold, 0),
        || {
            wal.append(&crate::numbering::version_record()?)?;
            new_file.end(&engine, &followed, &mut wal)
        },
    )?;
    drop(wal);
    drop(durable);
    // 9.2.0 — the sessions' descriptions went with the old file; each
    // writes its own again in front of its next record.
    state
        .wal_sessions_here
        .lock()
        .map_err(|_| String::from("WAL session set poisoned"))?
        .clear();
    state
        .wal_generation
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    drop(engine);
    Ok(())
}

/// `SPG_CHAOS_CHECKPOINT_EXIT_AFTER`: end the process after `step`.
fn crash_here(state: &ServerState, step: u64) {
    if state.chaos.checkpoint_exit_after == Some(step) {
        eprintln!("spg-server: chaos — exiting after checkpoint step {step}");
        std::process::exit(86);
    }
}

pub(crate) fn run_backup_command(
    stream: &mut TcpStream,
    state: &ServerState,
    intent: &BackupIntent,
) -> std::io::Result<()> {
    let result = match intent {
        BackupIntent::Full { path } => backup::take_full_backup(state, Path::new(path)),
        BackupIntent::Incremental { path, since } => {
            backup::take_incremental_backup(state, Path::new(path), *since)
        }
    };
    match result {
        // Re-use the existing `affected rows` slot to ship the
        // captured WAL position back to the caller — it's the
        // number an incremental backup will pass as SINCE.
        Ok(wal_pos) => write_frame(stream, &build_command_complete(wal_pos)),
        Err(e) => write_frame(
            stream,
            &build_error_response(&format!("backup failed: {e}")),
        ),
    }
}
