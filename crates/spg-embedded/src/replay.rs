//! Replaying WAL chunks onto an engine: what `Database::open_path`'s
//! recovery does, shared with point-in-time restore so that a restore
//! applies each record exactly as recovery would.

use std::path::{Path, PathBuf};

use spg_engine::{Engine, EngineError};

use crate::replay_statement::{self, QuarantinedStmt};
use crate::session_record::{self, Kind, Replaying};
use crate::split::split_statements_in;
use crate::{
    Database, WAL_V3_TYPE_DURABILITY_CHECKPOINT, WAL_V4_TYPE_AUTO_COMMIT_SQL,
    WAL_V4_TYPE_CHECKPOINT_MARKER, WAL_V4_TYPE_TX_COMMIT_SQL, WAL_V5_TYPE_ROW_REDO, io_err,
    kept_commits, parse_wal_records, row_changes,
};

/// What replaying a log did.
pub(crate) struct Replayed {
    pub(crate) applied: usize,
    /// The highest commit LSN any chunk carries, applied or not.
    pub(crate) max_lsn: u64,
    /// The LSN the snapshot already held, below which nothing applied.
    pub(crate) floor: Option<u64>,
    pub(crate) quarantined: Vec<QuarantinedStmt>,
}

/// Replay `chunks`, in order, onto `engine`: the records above the
/// snapshot's LSN (the snapshot loaded before already holds the rest)
/// that `include` accepts. `snapshot_floor` is handed the highest
/// checkpoint marker any chunk carries and answers the snapshot's LSN.
pub(crate) fn replay_chunks(
    chunks: &[PathBuf],
    engine: &mut Engine,
    include: &dyn Fn(u64, Option<i64>) -> bool,
    snapshot_floor: &dyn Fn(Option<u64>) -> Result<Option<u64>, EngineError>,
) -> Result<Replayed, EngineError> {
    let mut floor: Option<u64> = None;
    for chunk in chunks {
        let bytes = std::fs::read(chunk).map_err(io_err)?;
        if let Ok(records) = parse_wal_records(&bytes) {
            for r in records
                .iter()
                .filter(|r| r.type_byte == WAL_V4_TYPE_CHECKPOINT_MARKER)
            {
                let l = r.commit_lsn.unwrap_or(0);
                floor = Some(floor.map_or(l, |s| s.max(l)));
            }
        }
    }
    let floor = snapshot_floor(floor)?;
    let mut out = Replayed {
        applied: 0,
        max_lsn: 0,
        floor,
        quarantined: Vec::new(),
    };
    let mut session = Replaying::new(engine);
    for chunk in chunks {
        let bytes = std::fs::read(chunk).map_err(io_err)?;
        if bytes.is_empty() {
            continue;
        }
        let before = out.quarantined.len();
        let applied = replay_wal_filtered(
            &bytes,
            engine,
            &mut session,
            (floor, include),
            &mut out.quarantined,
        )
        .map_err(|m| EngineError::Storage(spg_storage::StorageError::Corrupt(m)))?;
        replay_statement::note(engine, chunk, &out.quarantined[before..]);
        out.applied = out.applied.saturating_add(applied);
        if let Ok(records) = parse_wal_records(&bytes) {
            if let Some(max) = records.iter().filter_map(|r| r.commit_lsn).max() {
                out.max_lsn = out.max_lsn.max(max);
            }
        }
    }
    Ok(out)
}

/// What [`Database::restore_from_wal`] replayed.
#[derive(Debug)]
pub struct WalReplay {
    /// The records it applied.
    pub applied: usize,
    /// The statements it skipped because they failed, as recovery's
    /// `quarantine-*.log` lines.
    pub quarantined: Vec<String>,
}

impl Database {
    /// Restore `snapshot` (as [`Database::restore`] does) and replay
    /// the WAL at `wal` (a chunk directory, or one chunk file) onto it
    /// as recovery replays it, taking only the records
    /// `include(commit_lsn, commit_unix_us)` accepts. A statement a
    /// release before 9.2.0 logged runs as it ran there and stops the
    /// replay if it fails; one this release logged that fails is
    /// skipped and reported. The database returned has no persistence:
    /// replayed rows never bypass a durable database's own WAL.
    pub fn restore_from_wal(
        snapshot: &[u8],
        wal: &Path,
        include: &dyn Fn(u64, Option<i64>) -> bool,
    ) -> Result<(Database, WalReplay), EngineError> {
        let mut db = Database::restore(snapshot)?;
        let chunks = if wal.is_dir() {
            sorted_wal_chunks(wal).map_err(io_err)?
        } else {
            vec![wal.to_path_buf()]
        };
        let replayed = replay_chunks(&chunks, &mut db.engine, include, &|f| Ok(f))?;
        let report = WalReplay {
            applied: replayed.applied,
            quarantined: replayed
                .quarantined
                .iter()
                .map(QuarantinedStmt::line)
                .collect(),
        };
        Ok((db, report))
    }
}

/// v7.19 — replay every record from `wal_bytes` whose
/// `commit_lsn` is strictly greater than `floor_lsn`. v3 records
/// (no LSN) and v4 records with `commit_lsn <= floor_lsn` are
/// skipped — the snapshot loaded ahead of this call already
/// reflects them, and re-applying would DuplicateTable /
/// double-insert. `floor_lsn` is `None` while no checkpoint marker
/// exists: v3 records of the legacy migration chunk then apply, the
/// pre-migration behaviour the migration preserves.
///
/// A record with an LSN applies only when `include(commit_lsn,
/// commit_unix_us)` holds too: recovery takes every one, a
/// point-in-time restore those up to its target.
///
/// Returns the count of records successfully applied. Same
/// torn-tail semantics as `replay_wal_into_engine`.
fn replay_wal_filtered(
    wal_bytes: &[u8],
    engine: &mut Engine,
    session: &mut Replaying,
    (floor_lsn, include): (Option<u64>, &dyn Fn(u64, Option<i64>) -> bool),
    quarantine: &mut Vec<QuarantinedStmt>,
) -> Result<usize, String> {
    let records = parse_wal_records(wal_bytes)?;
    let total_records = records.len();
    let mut applied = 0usize;
    // v7.37.8 — periodic heartbeat. Operators / mailrs see in the
    // container log that replay is making progress (or, if no line
    // appears for 30+ s, that it isn't). The `SPG_REPLAY_HEARTBEAT_MS`
    // env var tunes the cadence; 0 disables. Default 5 s — frequent
    // enough that mailrs's 15 s pool retries see at least one beat,
    // sparse enough not to flood normal startup logs.
    let heartbeat_ms = std::env::var("SPG_REPLAY_HEARTBEAT_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(5_000);
    let mut last_beat = std::time::Instant::now();
    let replay_started = last_beat;
    // v7.37.7 A.1 — per-record-type timing histogram gated on env var.
    // Records mailrs prod snapshot's WAL has ~thousands of WAL_V5_ROW_REDO
    // entries; v7.37.5 ack claimed batched apply_redo brought replay to
    // ~500ms but fresh-extract measurement shows ~250s. This histogram
    // splits ROW_REDO vs SQL re-execute time so the fix target is concrete.
    let timing = std::env::var_os("SPG_OPEN_PATH_TIMING").is_some();
    let mut redo_count = 0u64;
    let mut redo_us = 0u128;
    let mut sql_count = 0u64;
    let mut sql_us = 0u128;
    let mut marker_count = 0u64;
    let mut skip_count = 0u64;
    // a chunk's records are an older release's until it names this one
    let mut older = true;
    // what the record after an inputs record drew on; any other record
    // after it, applied or skipped, ends it
    let mut inputs = None;
    for r in &records {
        if r.type_byte == replay_statement::INPUTS {
            inputs = Some(replay_statement::decode_inputs(r.sql, r.offset)?);
            continue;
        }
        if Replaying::holds(r.type_byte) {
            session.hold(r.type_byte, r.sql, r.offset)?;
            continue;
        }
        let (drew, (held, reads)) = (inputs.take(), session.take());
        // Skip markers + non-SQL records.
        if r.type_byte == WAL_V3_TYPE_DURABILITY_CHECKPOINT
            || r.type_byte == WAL_V4_TYPE_CHECKPOINT_MARKER
            || r.type_byte == replay_statement::VERSION
        {
            if r.type_byte == replay_statement::VERSION && older {
                session.this_release(engine);
            }
            older &= r.type_byte != replay_statement::VERSION;
            marker_count += 1;
            continue;
        }
        // v4 SQL records carry an LSN. Apply iff strictly above
        // the snapshot floor.
        if r.type_byte == WAL_V4_TYPE_AUTO_COMMIT_SQL
            || r.type_byte == WAL_V4_TYPE_TX_COMMIT_SQL
            || r.type_byte == WAL_V5_TYPE_ROW_REDO
            || r.type_byte == row_changes::RECORD
            || r.type_byte == kept_commits::RECORD
            || r.type_byte == session_record::TX_PARTS
        {
            if let Some(lsn) = r.commit_lsn {
                if lsn <= floor_lsn.unwrap_or(0) || !include(lsn, r.commit_unix_us) {
                    skip_count += 1;
                    continue;
                }
            }
        }
        // v7.34 (crash-recovery P0 #2) — row-level redo record: apply the
        // physical changes directly (O(changed rows)) instead of
        // re-executing SQL (the O(records × rows) statement-replay that
        // hung the mailrs P0). The payload is `encode_redo_log` bytes, not
        // SQL, so it never enters the from_utf8 / split_statements path.
        if r.type_byte == WAL_V5_TYPE_ROW_REDO || r.type_byte == row_changes::RECORD {
            let t = std::time::Instant::now();
            if r.type_byte == row_changes::RECORD {
                row_changes::apply(engine, r.sql, r.offset)?;
            } else {
                let changes = spg_storage::decode_redo_log(r.sql)
                    .map_err(|e| format!("redo decode at offset {}: {e:?}", r.offset))?;
                engine
                    .apply_redo(&changes)
                    .map_err(|e| format!("redo apply at offset {}: {e:?}", r.offset))?;
            }
            redo_us += t.elapsed().as_micros();
            redo_count += 1;
            applied += 1;
            // v7.37.8 — emit heartbeat (operator visibility — see
            // CHANGELOG v7.37.8).
            if heartbeat_ms > 0 && last_beat.elapsed().as_millis() as u64 >= heartbeat_ms {
                eprintln!(
                    "[spg replay heartbeat] applied={applied}/{total_records} \
                     ({:.1}%, elapsed {:.1}s)",
                    100.0 * applied as f64 / total_records.max(1) as f64,
                    replay_started.elapsed().as_secs_f64()
                );
                last_beat = std::time::Instant::now();
            }
            continue;
        }
        // a record with no LSN is the migrated legacy log's, which any
        // snapshot a marker names already holds
        if floor_lsn.is_some() && r.commit_lsn.is_none() {
            skip_count += 1;
            continue;
        }
        let (limit, sql) = kept_commits::split(r.type_byte, r.sql, r.offset)?;
        engine.set_replay_commit_limit(limit);
        let parts = Replaying::parts(r.type_byte, sql, r.offset, held, &reads)?;
        // v7.21 — a tx-commit record carries the whole transaction
        // as a `";\n"`-joined script; auto-commit records are a
        // single statement, for which split_statements is a no-op.
        //
        // v7.30.1 (mailrs round-24 ask 2) — a statement the engine
        // REJECTS is quarantined, not fatal: "one statement failed
        // to replay" ≠ "the catalog is corrupt". Framing damage
        // (parse_wal_records / non-UTF-8 above) still errors — that
        // IS corruption. Subsequent statements of a tx script keep
        // applying: the bricking class is a no-op-at-runtime
        // statement that re-applies non-idempotently, and skipping
        // just it reconstructs the runtime state.
        let t = std::time::Instant::now();
        replay_statement::run_parts(engine, session, &parts, older, drew, r.offset, quarantine)?;
        sql_us += t.elapsed().as_micros();
        sql_count += 1;
        applied += 1;
        // v7.37.8 — emit heartbeat. Duplicated against the V5
        // ROW_REDO branch above; kept duplicated rather than
        // factored so the hot loop stays readable.
        if heartbeat_ms > 0 && last_beat.elapsed().as_millis() as u64 >= heartbeat_ms {
            eprintln!(
                "[spg replay heartbeat] applied={applied}/{total_records} \
                 ({:.1}%, elapsed {:.1}s)",
                100.0 * applied as f64 / total_records.max(1) as f64,
                replay_started.elapsed().as_secs_f64()
            );
            last_beat = std::time::Instant::now();
        }
    }
    if timing {
        eprintln!(
            "[replay_wal_filtered] total_records={} applied={} redo={} ({:.3}s) sql={} ({:.3}s) marker={} skip_lsn={}",
            records.len(),
            applied,
            redo_count,
            redo_us as f64 / 1_000_000.0,
            sql_count,
            sql_us as f64 / 1_000_000.0,
            marker_count,
            skip_count,
        );
    }
    Ok(applied)
}

/// v7.7.6 — replay the first `to_seq` records of the WAL at
/// `wal_path` into a fresh engine and write the resulting
/// catalog snapshot to `out_db_path`. Same semantics as
/// `spg revert --wal … --to-seq N --out …` from the CLI:
///
///   - `to_seq == 0` → snapshot is the empty catalog
///   - WAL records beyond `to_seq` are not applied
///   - durability-checkpoint markers (v3 type 0x02) are
///     consumed without counting against the budget
///
/// Returns the number of statements actually applied
/// (`≤ to_seq`). The output snapshot is byte-identical to
/// what `Database::open_path(out_db_path)` would consume on
/// a subsequent open.
///
/// This is the "rewind" operator for an embedded database
/// that has been corrupted by a poison statement or a
/// half-applied migration. Pair with `cold_segment_paths`
/// preservation if your cold-tier files are still on disk.
///
/// # Errors
///
/// - `wal_path` unreadable or truncated mid-record
/// - WAL record decodes to invalid UTF-8 SQL
/// - WAL record's SQL is rejected by the engine
/// - `out_db_path` unwritable
pub fn revert_wal_to_seq(
    wal_path: impl AsRef<Path>,
    to_seq: u64,
    out_db_path: impl AsRef<Path>,
) -> Result<u64, EngineError> {
    // v7.19 — accept either a single-file legacy WAL (v7.18 and
    // earlier layout) or a chunked WAL directory (v7.19+). For a
    // directory, concatenate every `.wal` chunk in sorted order
    // — the same order open_path replays them in — so revert
    // sees the full record stream.
    let path = wal_path.as_ref();
    let wal_bytes = if path.is_dir() {
        let mut combined = Vec::new();
        let chunks = sorted_wal_chunks(path).map_err(io_err)?;
        for chunk in chunks {
            let bytes = std::fs::read(&chunk).map_err(io_err)?;
            combined.extend_from_slice(&bytes);
        }
        combined
    } else {
        std::fs::read(path).map_err(io_err)?
    };
    // v7.37.8 — switched from `decode_wal_record` (V1-V3 SQL-only) to
    // `parse_wal_records` + per-type dispatch, mirroring
    // `replay_wal_filtered`. The pre-v7.37.8 path silently mis-parsed
    // V4/V5 framed records as "truncated" because their length
    // headers carry the V2_SENTINEL / V3_FLAG bits that
    // `decode_wal_record`'s legacy header-decode never strips. v7.37.8
    // flips `SPG_WAL_ROW_REDO` default ON, so freshly written WALs
    // are V5 ROW_REDO; the PITR utility must understand them too.
    let mut engine = Engine::new();
    let mut session = Replaying::new(&engine);
    let mut older = true;
    let corrupt = |m: String| EngineError::Storage(spg_storage::StorageError::Corrupt(m));
    let mut applied = 0u64;
    let mut inputs = None;
    let records = parse_wal_records(&wal_bytes)
        .map_err(|m| EngineError::Storage(spg_storage::StorageError::Corrupt(m)))?;
    for r in &records {
        if applied >= to_seq {
            break;
        }
        if r.type_byte == replay_statement::INPUTS {
            inputs = Some(
                replay_statement::decode_inputs(r.sql, r.offset)
                    .map_err(|m| EngineError::Storage(spg_storage::StorageError::Corrupt(m)))?,
            );
            continue;
        }
        if Replaying::holds(r.type_byte) {
            session
                .hold(r.type_byte, r.sql, r.offset)
                .map_err(corrupt)?;
            continue;
        }
        let (mut drew, (held, reads)) = (inputs.take(), session.take());
        // Markers don't count toward the seq budget — they're metadata.
        if r.type_byte == WAL_V3_TYPE_DURABILITY_CHECKPOINT
            || r.type_byte == WAL_V4_TYPE_CHECKPOINT_MARKER
            || r.type_byte == replay_statement::VERSION
        {
            if r.type_byte == replay_statement::VERSION && older {
                session.this_release(&mut engine);
                older = false;
            }
            continue;
        }
        if r.type_byte == WAL_V5_TYPE_ROW_REDO {
            let changes = spg_storage::decode_redo_log(r.sql).map_err(|e| {
                EngineError::Storage(spg_storage::StorageError::Corrupt(format!(
                    "PITR: redo decode at offset {}: {e:?}",
                    r.offset
                )))
            })?;
            engine.apply_redo(&changes)?;
            applied += 1;
            continue;
        }
        if r.type_byte == row_changes::RECORD {
            row_changes::apply(&mut engine, r.sql, r.offset)
                .map_err(|m| EngineError::Storage(spg_storage::StorageError::Corrupt(m)))?;
            applied += 1;
            continue;
        }
        // V1-V3 (legacy SQL) and V4 AUTO_COMMIT_SQL / TX_COMMIT_SQL —
        // re-execute the SQL payload.
        let parts =
            Replaying::parts(r.type_byte, r.sql, r.offset, held, &reads).map_err(corrupt)?;
        for part in &parts {
            let lexing = session.enter(&mut engine, part);
            let mut reads = part.reads;
            for stmt in split_statements_in(part.sql, lexing) {
                let input = (drew.take(), core::mem::take(&mut reads));
                let run = || replay_statement::execute(&mut engine, stmt, input);
                spg_engine::replaying_committed(|| match part.kind {
                    Kind::Printed => spg_engine::reading_printed(run),
                    Kind::Verbatim => run(),
                })?;
            }
            session.leave(&mut engine, older);
        }
        applied += 1;
    }
    let snapshot = engine.snapshot();
    std::fs::write(out_db_path.as_ref(), &snapshot).map_err(io_err)?;
    Ok(applied)
}

/// Every `.wal` chunk in `wal_dir`, in the order recovery replays
/// them: by the leading LSN in the `<unix_us>_<leading_lsn>.wal` name.
/// The LSN only grows, while the wall clock can step back between two
/// rotations. A name without a readable LSN sorts first; equal LSNs
/// fall back to the whole name.
pub fn sorted_wal_chunks(wal_dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    let read_dir = match std::fs::read_dir(wal_dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(paths),
        Err(e) => return Err(e),
    };
    for entry in read_dir {
        let path = entry?.path();
        if path.extension().and_then(|s| s.to_str()) == Some("wal") {
            paths.push(path);
        }
    }
    paths.sort_by_cached_key(|p| (leading_lsn(p), p.file_name().map(|n| n.to_os_string())));
    Ok(paths)
}

fn leading_lsn(chunk: &Path) -> u64 {
    chunk
        .file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| s.split_once('_'))
        .and_then(|(_, lsn)| u64::from_str_radix(lsn, 16).ok())
        .unwrap_or(0)
}
