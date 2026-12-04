//! Upgrade of the single-file WAL (`<db>.wal` as a regular file, written
//! by releases before the chunked layout) to the chunk directory at the
//! same path.
//!
//! The directory cannot be created while the file holds its name, so the
//! new layout is built under a staging name first and made durable, and
//! only then is the old file removed and the staging directory renamed
//! into place. Whatever step a crash interrupts, the disk holds either
//! the complete old file or a complete staging directory:
//!
//! - old file present: it is the only authority; a staging directory
//!   beside it may be partial and is rebuilt from the file
//! - old file gone, staging present: the staging directory was durable
//!   before the file was removed, so it is renamed into place

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::{EngineError, chunk_filename, fsync_dir, io_err};

/// Name the old single file's content takes inside the chunk directory:
/// the smallest possible chunk name, so every later chunk sorts after it.
fn legacy_chunk_filename() -> String {
    chunk_filename(0, 0)
}

fn staging_path(wal_path: &Path) -> PathBuf {
    let mut name = wal_path.as_os_str().to_os_string();
    name.push(".upgrading");
    PathBuf::from(name)
}

fn parent_dir(path: &Path) -> &Path {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
}

/// Bring a single-file WAL at `wal_path`, or an upgrade a crash left
/// half done, to the chunk-directory layout. A no-op when neither the
/// file nor a staging directory exists.
pub(crate) fn upgrade(wal_path: &Path) -> Result<(), EngineError> {
    let staging = staging_path(wal_path);
    let parent = parent_dir(wal_path);
    if wal_path.is_file() {
        if staging.exists() {
            std::fs::remove_dir_all(&staging).map_err(io_err)?;
        }
        let bytes = std::fs::read(wal_path).map_err(io_err)?;
        std::fs::create_dir(&staging).map_err(io_err)?;
        spg_engine::injection_point!("legacy_wal_upgrade_staging_created", &staging);
        if !bytes.is_empty() {
            let mut f = File::create(staging.join(legacy_chunk_filename())).map_err(io_err)?;
            f.write_all(&bytes).map_err(io_err)?;
            f.sync_all().map_err(io_err)?;
        }
        fsync_dir(&staging);
        fsync_dir(parent);
        spg_engine::injection_point!("legacy_wal_upgrade_staged", &staging);
        std::fs::remove_file(wal_path).map_err(io_err)?;
        fsync_dir(parent);
        spg_engine::injection_point!("legacy_wal_upgrade_old_removed", &staging);
    } else if !staging.is_dir() {
        return Ok(());
    }
    std::fs::rename(&staging, wal_path).map_err(io_err)?;
    fsync_dir(parent);
    Ok(())
}
