//! Where in its primary's log a follower is, in two files beside its own.
//!
//! `<wal>.follow_base` ties the two logs together: from its own LSN `L0` on,
//! the follower's log is the primary's from `P0` on, so where the log ends
//! says what to ask for next. `wal_file::WalFile` writes and ends that pair.
//!
//! `<wal>.applied_pos` is one number, the primary's position up to which
//! records are applied. It decides while there is no pair.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// The follower's thread and a client's append or checkpoint write the same
/// file, each over the one temporary name.
static WRITING: Mutex<()> = Mutex::new(());

fn beside(wal_path: &Path, suffix: &str) -> PathBuf {
    let mut name = wal_path
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
        .unwrap_or_default();
    name.push(suffix);
    wal_path.with_file_name(name)
}

/// Replace `<wal><suffix>` by `bytes`: durable, and whole at any stop.
fn write_beside(wal_path: &Path, suffix: &str, bytes: &[u8]) -> std::io::Result<()> {
    let _one = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let dst = beside(wal_path, suffix);
    let tmp = beside(wal_path, &format!("{suffix}.tmp"));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, &dst)?;
    if let Some(dir) = dst.parent() {
        crate::fsync_dir(dir);
    }
    Ok(())
}

pub(crate) fn read_applied(wal_path: &Path) -> Option<u64> {
    let bytes = std::fs::read(beside(wal_path, ".applied_pos")).ok()?;
    Some(u64::from_le_bytes(bytes.try_into().ok()?))
}

pub(crate) fn write_applied(wal_path: &Path, pos: u64) -> std::io::Result<()> {
    write_beside(wal_path, ".applied_pos", &pos.to_le_bytes())
}

/// `(P0, L0)`; `None` for a file of another length.
pub(crate) fn read_pair(wal_path: &Path) -> Option<(u64, u64)> {
    let bytes = std::fs::read(beside(wal_path, ".follow_base")).ok()?;
    let bytes: [u8; 16] = bytes.try_into().ok()?;
    let (p0, l0) = bytes.split_at(8);
    Some((
        u64::from_le_bytes(p0.try_into().ok()?),
        u64::from_le_bytes(l0.try_into().ok()?),
    ))
}

pub(crate) fn write_pair(wal_path: &Path, (p0, l0): (u64, u64)) -> std::io::Result<()> {
    let bytes = [p0.to_le_bytes(), l0.to_le_bytes()].concat();
    write_beside(wal_path, ".follow_base", &bytes)
}

pub(crate) fn remove_pair(wal_path: &Path) -> std::io::Result<()> {
    std::fs::remove_file(beside(wal_path, ".follow_base"))?;
    if let Some(dir) = wal_path.parent() {
        crate::fsync_dir(dir);
    }
    Ok(())
}

/// Following begins with a new copy of the primary: from position 0 it sends
/// one, whether or not it still has its first log.
pub(crate) fn ask_for_a_copy(wal_path: &Path) -> std::io::Result<()> {
    write_applied(wal_path, 0)?;
    remove_pair(wal_path)
}

/// `SPG_REPLAY_UPTO` in front of the records' end of the log at `wal_path`
/// stops a follower's start: it asks its primary for what is behind that end,
/// so the records held back would never come. The zeros written ahead of the
/// records are no part of them.
pub(crate) fn refuse_held_back(log: &[u8], upto: usize, wal_path: &Path) -> std::io::Result<()> {
    let end = crate::wal::records_end(log);
    if upto >= end {
        return Ok(());
    }
    Err(std::io::Error::other(format!(
        "SPG_REPLAY_UPTO={upto} is in front of the end of {} ({end}) and SPG_FOLLOW_OF is set: \
         a follower's position is its log's end. Start without one of the two. No file was changed.",
        wal_path.display()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_threads_can_write_the_position() {
        let path = crate::wal_file::followed::tests::empty_log("two");
        std::thread::scope(|s| {
            for pos in [1, 2] {
                let path = &path;
                s.spawn(move || {
                    for _ in 0..100 {
                        write_applied(path, pos).unwrap();
                    }
                });
            }
        });
        assert!(matches!(read_applied(&path), Some(1 | 2)));
    }
}
