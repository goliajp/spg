//! The WAL file a checkpoint starts: the steps that replace the old file
//! (`CHECKPOINT`, and startup after replaying an older release's log), and
//! the records the new file begins with.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::wal_file::WalFile;
use crate::write_atomic;

/// Checkpoint steps 1 to 3 (see `perform_checkpoint`): the manifest pairing
/// `snapshot` with none of `wal`, the snapshot, and a new WAL file starting
/// where `wal` ends, which `start_file` puts in its place. `after` runs
/// after each step.
pub(crate) fn snapshot_and_new_file(
    db_path: &Path,
    wal_path: &Path,
    wal: &mut WalFile,
    snapshot: &[u8],
    cold_paths: &BTreeMap<u32, PathBuf>,
    start_file: impl FnOnce(&mut WalFile, &Path, u64) -> std::io::Result<()>,
    after: impl Fn(u64),
) -> Result<(), String> {
    let old_len = wal.end_offset();
    let end = wal.lsn_at(old_len);
    crate::try_write_manifest(db_path, snapshot, cold_paths, old_len)
        .map_err(|e| format!("CHECKPOINT manifest write failed: {e}"))?;
    after(1);
    write_atomic(db_path, snapshot)
        .map_err(|e| format!("CHECKPOINT snapshot write failed: {e}"))?;
    after(2);
    start_file(wal, wal_path, end)
        .map_err(|e| format!("CHECKPOINT could not start a new WAL file: {e}"))?;
    after(3);
    Ok(())
}

/// Checkpoint step 4, once the new file exists: `manifest` pairs the
/// snapshot with the new file from its start, then `version` writes the
/// record naming this release at the file's head.
///
/// Either failing leaves the new file unfit for writes, so every later one
/// is refused until a restart (`poisoned`): the manifest would still say to
/// skip the old file's length of the new one, and a statement after a
/// missing `VERSION` with no `SESSION` prefix would replay as a release
/// before 9.2.0 ran it.
pub(crate) fn head_new_file(
    poisoned: &AtomicBool,
    manifest: impl FnOnce() -> std::io::Result<()>,
    version: impl FnOnce() -> std::io::Result<()>,
) -> Result<(), String> {
    let done = manifest()
        .map_err(|e| format!("CHECKPOINT manifest write failed: {e}"))
        .and_then(|()| {
            version().map_err(|e| format!("CHECKPOINT could not write the WAL's version: {e}"))
        });
    if done.is_err() {
        poisoned.store(true, Ordering::Release);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full() -> std::io::Result<()> {
        Err(std::io::Error::other("no space left on device"))
    }

    #[test]
    fn a_new_file_without_its_version_refuses_writes() {
        let poisoned = AtomicBool::new(false);
        let e = head_new_file(&poisoned, || Ok(()), full).unwrap_err();
        assert!(e.contains("WAL's version"), "{e}");
        assert!(poisoned.load(Ordering::Acquire));
    }

    #[test]
    fn a_new_file_without_its_manifest_refuses_writes() {
        let poisoned = AtomicBool::new(false);
        let mut wrote_version = false;
        let e = head_new_file(&poisoned, full, || {
            wrote_version = true;
            Ok(())
        })
        .unwrap_err();
        assert!(e.contains("manifest"), "{e}");
        assert!(poisoned.load(Ordering::Acquire));
        assert!(!wrote_version);
    }

    #[test]
    fn a_headed_new_file_takes_writes() {
        let poisoned = AtomicBool::new(false);
        head_new_file(&poisoned, || Ok(()), || Ok(())).unwrap();
        assert!(!poisoned.load(Ordering::Acquire));
    }
}
