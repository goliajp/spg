//! Getting a database open again when its WAL holds a failing record
//! with intact records after it, which open refuses.
//!
//! Releases before 9.2.0 neither verified every record nor cut a torn
//! tail, so one that reopened a database after a crash appended its
//! later records behind the torn bytes. Salvage cuts the log at the last
//! intact record before the damage. The records after that point are no
//! longer replayed, so this runs only when an operator asks for it, and
//! every byte it takes out of the log is kept beside it.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use spg_engine::EngineError;
use spg_storage::StorageError;

use crate::wal_scan::scan;
use crate::{
    LockRegistryGuard, WAL_V4_TYPE_CHECKPOINT_MARKER, acquire_path_lock, io_err, legacy_wal,
    snapshot_lsn, sorted_wal_chunks, wall_clock_micros,
};

/// What [`salvage_wal`] cut.
#[derive(Debug, Clone)]
pub struct WalSalvage {
    /// The chunk the damage is in.
    pub chunk: PathBuf,
    /// The chunk's length now: the end of its last intact record before
    /// the damage.
    pub cut_at: u64,
    /// How many bytes were cut from the chunk.
    pub cut_len: u64,
    /// The file holding those bytes, unchanged.
    pub saved_to: PathBuf,
    /// Chunks after the damaged one, moved out of the log: (from, to).
    pub moved: Vec<(PathBuf, PathBuf)>,
    /// The LSN the snapshot holds the log up to, when a checkpoint
    /// marker saying so was among the cut records and is now recorded
    /// beside the snapshot.
    pub snapshot_lsn: Option<u64>,
    /// Commits among the cut records the snapshot does not hold: they
    /// are no longer replayed.
    pub lost_commits: usize,
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn corrupt(m: String) -> EngineError {
    EngineError::Storage(StorageError::Corrupt(m))
}

/// Name the salvage command in an open refused for damage in the WAL.
pub(crate) fn hint(db_path: &Path) -> impl Fn(EngineError) -> EngineError + '_ {
    move |e| match e {
        EngineError::Storage(StorageError::Corrupt(m)) if m.contains("WAL corrupt:") => {
            corrupt(format!(
                "{m}. To open the database, run `spg wal-salvage --db {}` (spgctl): it cuts the \
                 WAL at the last intact record before the damage and keeps the cut bytes in a \
                 file beside the WAL; commits after the damage are not replayed",
                db_path.display()
            ))
        }
        other => other,
    }
}

/// Cut the WAL of the database at `db_path` at the last intact record
/// before its first damage; `None` when it has none. Refuses while
/// another handle holds the database's lock.
pub fn salvage_wal(db_path: impl AsRef<Path>) -> Result<Option<WalSalvage>, EngineError> {
    let db_path = db_path.as_ref();
    let lock_path = with_suffix(db_path, ".lock");
    let _registered = LockRegistryGuard::try_acquire(&lock_path)?;
    acquire_path_lock(&lock_path)?;
    let out = salvage_locked(db_path);
    std::fs::remove_dir_all(&lock_path).map_err(io_err)?;
    out
}

/// Make the entries of `dir` durable.
fn sync_dir(dir: &Path) -> Result<(), EngineError> {
    std::fs::File::open(dir)
        .and_then(|f| f.sync_all())
        .map_err(io_err)
}

/// Rename `from` to `to`, refusing when `to` exists rather than
/// replacing it.
fn move_aside(from: &Path, to: &Path) -> Result<(), EngineError> {
    if to.try_exists().map_err(io_err)? {
        return Err(corrupt(format!(
            "{} exists; refusing to move {} over it",
            to.display(),
            from.display()
        )));
    }
    std::fs::rename(from, to).map_err(io_err)
}

/// A record of the log: (chunk index, offset, type, commit LSN).
type Seen = (usize, usize, u8, Option<u64>);

fn salvage_locked(db_path: &Path) -> Result<Option<WalSalvage>, EngineError> {
    let wal_dir = with_suffix(db_path, ".wal");
    legacy_wal::upgrade(&wal_dir)?;
    let chunks = sorted_wal_chunks(&wal_dir).map_err(io_err)?;
    let mut seen: Vec<Seen> = Vec::new();
    let mut damage: Option<(usize, usize)> = None;
    for (i, chunk) in chunks.iter().enumerate() {
        let bytes = std::fs::read(chunk).map_err(io_err)?;
        let mut start = 0;
        loop {
            let s = scan(&bytes, start).map_err(corrupt)?;
            seen.extend(
                s.records
                    .iter()
                    .map(|r| (i, r.offset, r.type_byte, r.commit_lsn)),
            );
            let Some(d) = s.damage else { break };
            damage.get_or_insert((i, d.at));
            start = d.next;
        }
    }
    let Some((i, at)) = damage else {
        return Ok(None);
    };
    let is_cut = |r: &Seen| r.0 > i || (r.0 == i && r.1 >= at);
    let max_marker = |cut: bool| {
        seen.iter()
            .filter(|r| r.2 == WAL_V4_TYPE_CHECKPOINT_MARKER && (cut || !is_cut(r)))
            .filter_map(|r| r.3)
            .max()
    };

    let chunk = chunks[i].clone();
    let bytes = std::fs::read(&chunk).map_err(io_err)?;
    let stamp = format!(".cut-{:016x}", wall_clock_micros());
    let saved_to = with_suffix(&wal_dir, &stamp);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&saved_to)
        .map_err(io_err)?;
    f.write_all(&bytes[at..]).map_err(io_err)?;
    f.sync_all().map_err(io_err)?;

    // the snapshot was written before a marker that is now cut; without
    // its LSN, replay would apply again the records it already holds
    let kept_floor = snapshot_lsn::floor(db_path, max_marker(false))?;
    let all = max_marker(true);
    let snapshot_lsn = match all {
        Some(m) if db_path.exists() && kept_floor.is_none_or(|k| m > k) => {
            let snapshot = std::fs::read(db_path).map_err(io_err)?;
            snapshot_lsn::write(db_path, m, &snapshot)?;
            Some(m)
        }
        _ => None,
    };
    let floor = snapshot_lsn.or(kept_floor).unwrap_or(0);
    let lost_commits = seen
        .iter()
        .filter(|r| is_cut(r) && r.2 != WAL_V4_TYPE_CHECKPOINT_MARKER)
        .filter(|r| r.3.is_none_or(|l| l > floor))
        .count();

    let mut moved = Vec::new();
    for later in &chunks[i + 1..] {
        let name = later
            .file_name()
            .expect("a chunk has a name")
            .to_string_lossy();
        let to = with_suffix(&wal_dir, &format!("{stamp}.{name}"));
        move_aside(later, &to)?;
        moved.push((later.clone(), to));
    }
    // the saved bytes, the snapshot's LSN and the moved chunks must all
    // be on disk under their new names before the cut is
    let parent = saved_to.parent().expect("the WAL directory has a parent");
    sync_dir(parent)?;
    sync_dir(&wal_dir)?;
    let f = OpenOptions::new()
        .write(true)
        .open(&chunk)
        .map_err(io_err)?;
    f.set_len(at as u64).map_err(io_err)?;
    f.sync_all().map_err(io_err)?;
    Ok(Some(WalSalvage {
        chunk,
        cut_at: at as u64,
        cut_len: (bytes.len() - at) as u64,
        saved_to,
        moved,
        snapshot_lsn,
        lost_commits,
    }))
}

#[cfg(test)]
mod tests {
    use super::move_aside;

    #[test]
    fn move_aside_never_replaces_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("chunk.wal");
        let to = dir.path().join("db.spg.wal.cut-1.chunk.wal");
        std::fs::write(&from, b"later chunk").unwrap();
        std::fs::write(&to, b"saved earlier").unwrap();
        let err = move_aside(&from, &to).unwrap_err();
        assert!(format!("{err}").contains("exists"), "{err}");
        assert_eq!(std::fs::read(&to).unwrap(), b"saved earlier");
        assert_eq!(std::fs::read(&from).unwrap(), b"later chunk");
    }
}
