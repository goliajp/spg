//! The LSN a snapshot holds the log up to, kept beside it in
//! `<db>.lsn`.
//!
//! A checkpoint renames its snapshot into place before it logs the
//! marker that carries the same LSN, so a crash between the two leaves a
//! snapshot newer than any marker. Replaying from the older marker would
//! apply again rows the snapshot already holds: an insert duplicates its
//! key, and a delete or update finds its row gone and refuses the open.
//! The file is written and made durable before the rename, and names the
//! snapshot it describes by length and CRC-32C, so one written for a
//! snapshot whose rename never happened is not believed.

use std::io::Write;
use std::path::{Path, PathBuf};

use spg_engine::EngineError;

use crate::{fsync_dir, io_err};

fn path(db_path: &Path) -> PathBuf {
    let mut name = db_path.as_os_str().to_os_string();
    name.push(".lsn");
    PathBuf::from(name)
}

fn describe(lsn: u64, snapshot: &[u8]) -> [u8; 20] {
    let mut out = [0u8; 20];
    out[..8].copy_from_slice(&lsn.to_le_bytes());
    out[8..16].copy_from_slice(&(snapshot.len() as u64).to_le_bytes());
    out[16..].copy_from_slice(&spg_crypto::crc32c::crc32c(snapshot).to_le_bytes());
    out
}

/// Record that `snapshot`, about to replace `db_path`, holds the log up
/// to `lsn`; durable when this returns.
pub(crate) fn write(db_path: &Path, lsn: u64, snapshot: &[u8]) -> Result<(), EngineError> {
    let p = path(db_path);
    let mut f = std::fs::File::create(&p).map_err(io_err)?;
    f.write_all(&describe(lsn, snapshot)).map_err(io_err)?;
    f.sync_all().map_err(io_err)?;
    if let Some(parent) = p.parent() {
        fsync_dir(parent);
    }
    Ok(())
}

/// The LSN replay starts above: the higher of the log's last marker and
/// what the snapshot at `db_path` says it holds. The snapshot is read
/// only when its file claims more than the marker, which is the crash
/// this exists for.
pub(crate) fn floor(db_path: &Path, marker: Option<u64>) -> Result<Option<u64>, EngineError> {
    let Ok(bytes) = std::fs::read(path(db_path)) else {
        return Ok(marker);
    };
    let Ok(said) = <[u8; 20]>::try_from(bytes.as_slice()) else {
        return Ok(marker);
    };
    let lsn = u64::from_le_bytes(said[..8].try_into().expect("eight bytes"));
    if marker.is_some_and(|m| m >= lsn) || !db_path.exists() {
        return Ok(marker);
    }
    let snapshot = std::fs::read(db_path).map_err(io_err)?;
    Ok(if describe(lsn, &snapshot) == said {
        Some(lsn)
    } else {
        marker
    })
}
