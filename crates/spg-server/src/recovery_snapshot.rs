//! What recovery writes once it has replayed the WAL: the engine as the
//! snapshot, and, after statements a release before 9.2.0 logged, a new
//! WAL file, so those are replayed once and every record after them is
//! this release's.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use spg_engine::Engine;

use crate::{write_atomic, write_manifest_alongside};

/// Write the recovered engine as the snapshot, paired with where recovery
/// stopped reading the WAL. Nothing for a follower, whose engine pairs
/// with no point of the log it can name (its primary's open transactions).
pub(crate) fn persist_recovered(
    engine: &Engine,
    p: &Path,
    folded_to: Option<u64>,
    cold_segment_paths: &BTreeMap<u32, PathBuf>,
) {
    let Some(wal_baseline) = folded_to else {
        return;
    };
    let snapshot = engine.snapshot();
    if let Err(e) = write_atomic(p, &snapshot) {
        eprintln!("spg-server: warning — failed to persist the recovered catalog: {e}");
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

/// A checkpoint at startup, after replaying an older release's statements:
/// the snapshot, and a new WAL file that starts with this release's
/// version. Without it the old statements stay in the log and are replayed
/// again, by whatever release starts next, at every start.
pub(crate) fn checkpoint_after_older_release(
    engine: &Engine,
    db_path: &Path,
    wal_path: &Path,
    cold_paths: &BTreeMap<u32, PathBuf>,
) -> std::io::Result<()> {
    let snapshot = engine.snapshot();
    let mut wal = crate::wal_file::WalFile::open_append(wal_path)?;
    crate::commands::checkpoint_file::snapshot_and_new_file(
        db_path,
        wal_path,
        &mut wal,
        &snapshot,
        cold_paths,
        |_| {},
    )
    .map_err(std::io::Error::other)?;
    crate::try_write_manifest(db_path, &snapshot, cold_paths, 0)?;
    wal.append(&crate::numbering::version_record()?)?;
    // the append zero-filled the file ahead; the next open takes the
    // file's length for where its records end
    let end = wal.end_offset();
    wal.cut(end)?;
    wal.file().sync_data()
}
