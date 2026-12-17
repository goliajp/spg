//! `COMPACT COLD SEGMENTS`, and the cold-segment files a checkpoint's
//! manifest lists.

use std::fs;
use std::net::TcpStream;
use std::path::{Path, PathBuf};

use spg_wire::{build_command_complete, build_error_response};

use crate::wire::write_frame;
use crate::{ServerState, parse_env_u64};

/// v6.7.3 — parse `COMPACT COLD SEGMENTS` (case-insensitive,
/// whitespace-tolerant, trailing semicolon optional). The v6.7.3
/// SQL form takes no arguments; a future v6.7.x can extend with
/// `WHERE` predicates (currently STABILITY carve-out).
pub(crate) fn parse_compact_cold_segments_intent(sql: &str) -> bool {
    let trimmed = spg_sql::tx_control::statement_text(sql)
        .trim()
        .trim_end_matches(';')
        .trim();
    let mut parts = trimmed.split_whitespace();
    matches!(parts.next(), Some(w) if w.eq_ignore_ascii_case("compact"))
        && matches!(parts.next(), Some(w) if w.eq_ignore_ascii_case("cold"))
        && matches!(parts.next(), Some(w) if w.eq_ignore_ascii_case("segments"))
        && parts.next().is_none()
}

/// v6.7.3 — read `SPG_COMPACTION_TARGET_SEGMENT_BYTES` (default
/// `COMPACTION_TARGET_DEFAULT_BYTES` = 4 MiB). Cached after first
/// call. Invalid values fall through to the default — operators
/// reading the spg-server stderr will see the parse failure.
pub(crate) fn compaction_target_bytes() -> u64 {
    static CHECKED: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *CHECKED.get_or_init(|| {
        parse_env_u64("SPG_COMPACTION_TARGET_SEGMENT_BYTES")
            .unwrap_or(spg_engine::COMPACTION_TARGET_DEFAULT_BYTES)
    })
}

/// v6.7.3 — `COMPACT COLD SEGMENTS` handler. Takes the engine
/// write lock, runs `Engine::compact_cold_segments_with_target` and
/// [`save_segments`]. Returns one `CommandComplete` carrying the count of merges that
/// ran, or an error naming each index that failed, the other merges kept.
pub(crate) fn run_compact_cold_segments_command(
    stream: &mut TcpStream,
    state: &ServerState,
) -> std::io::Result<()> {
    let target = compaction_target_bytes();
    let mut engine = crate::handles::write(state)
        .map_err(|_| std::io::Error::other("engine rwlock poisoned"))?;
    if engine.in_transaction() {
        return write_frame(
            stream,
            &build_error_response(
                "COMPACT COLD SEGMENTS refused: an open transaction is in flight",
            ),
        );
    }
    let reports = match engine.compact_cold_segments_with_target(target) {
        Ok(r) => r,
        Err(e) => {
            return write_frame(
                stream,
                &build_error_response(&format!("COMPACT COLD SEGMENTS failed: {e:?}")),
            );
        }
    };
    let merged_count = (reports.iter())
        .filter(|(_, _, r)| r.merged_segment_id.is_some())
        .count();
    for (table, index, report) in &reports {
        if !report.left_out.is_empty() {
            eprintln!(
                "spg-server: COMPACT left segments {:?} of {table}.{index} as they are: \
                 their rows cannot be rewritten faithfully",
                report.left_out
            );
        }
    }
    let mut failed: Vec<String> = (reports.iter())
        .filter_map(|(t, i, r)| Some(format!("{t}.{i}: {}", r.failed.as_ref()?)))
        .collect();
    // the engine lock is held, so no checkpoint reads the files half written
    if let Some(db_path) = state.db_path.as_deref() {
        if let Err(e) = save_segments(state, engine.catalog(), db_path) {
            failed.push(format!(
                "writing a merged segment, which CHECKPOINT will try again: {e}"
            ));
        }
        state.metrics.cold_segments.store(
            engine.catalog().cold_segment_count() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
    }
    drop(engine);
    if !failed.is_empty() {
        let text = format!(
            "COMPACT COLD SEGMENTS failed on {}; {merged_count} other merges were kept",
            failed.join("; ")
        );
        return write_frame(stream, &build_error_response(&text));
    }
    write_frame(stream, &build_command_complete(merged_count as u64))
}

/// Gives every segment of `catalog` its file and forgets the files of those
/// a compaction retired. Every checkpoint does this first: a snapshot naming
/// a segment that is in memory only loses its rows. The caller holds the
/// engine lock.
pub(crate) fn save_segments(
    state: &ServerState,
    catalog: &spg_storage::Catalog,
    db_path: &Path,
) -> std::io::Result<()> {
    let mut paths = (state.cold_segment_paths.lock())
        .map_err(|_| std::io::Error::other("cold segment paths poisoned"))?;
    for id in catalog.cold_segment_ids_global() {
        if let Some(segment) = catalog.cold_segment(id)
            && !paths.contains_key(&id)
        {
            let path = write_segment_file(db_path, id, segment.bytes())?;
            paths.insert(id, path);
        }
    }
    paths.retain(|id, _| catalog.cold_segment(*id).is_some());
    Ok(())
}

/// Writes `bytes` to `<parent>/<db_stem>.spg/segments/seg_<id>.spg` via the
/// same tmp+rename atomicity that `freezer::persist_segment` uses.
/// Honours the v6.6.2 segment v2-envelope compression knob (`SPG_SEGMENT_COMPRESSION`).
fn write_segment_file(db_path: &Path, id: u32, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let parent = db_path.parent().unwrap_or_else(|| Path::new("."));
    let stem = db_path
        .file_stem()
        .unwrap_or_else(|| std::ffi::OsStr::new("db"))
        .to_string_lossy();
    let seg_dir = parent.join(format!("{stem}.spg")).join("segments");
    fs::create_dir_all(&seg_dir)?;
    let final_path = seg_dir.join(format!("seg_{id}.spg"));
    let tmp_path = seg_dir.join(format!("seg_{id}.spg.tmp"));
    let bytes_to_write = if std::env::var("SPG_SEGMENT_COMPRESSION")
        .map_or(true, |v| !v.eq_ignore_ascii_case("none"))
    {
        spg_storage::wrap_v2_envelope(bytes.to_vec(), true)
    } else {
        bytes.to_vec()
    };
    // v7.39 (round 147, durable-rename audit) — fsync bytes + dir entry so a
    // crash cannot leave the catalog referencing an empty / missing segment.
    {
        use std::io::Write;
        let mut f = fs::File::create(&tmp_path)?;
        f.write_all(&bytes_to_write)?;
        f.sync_all()?;
    }
    fs::rename(&tmp_path, &final_path)?;
    crate::fsync_dir(&seg_dir);
    Ok(final_path)
}
