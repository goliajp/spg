//! What the primary's sessions had set where a follower's log stops being
//! the primary's: a checkpoint starts a new file, a start without
//! `SPG_FOLLOW_OF` writes records of its own.
//!
//! The primary describes a session once, in front of its first record, and
//! not again for a stream that goes on. Without the description here, a
//! `CREATE TABLE` behind it went into another schema than on the primary.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use spg_engine::Engine;

use super::follower_exit::{Place, reached};
use super::{follow_log, position};
use crate::ServerState;
use crate::wal_file::followed::{end_range, followed_range};
use crate::wal_file::{NextFile, WalFile};
use crate::wal_session::{ReplayState, encode_run_start, encode_session_open};

/// `<wal>.follow_sessions`: the primary's position, and the records that
/// describe its sessions there.
fn beside(wal_path: &Path) -> PathBuf {
    let mut name = wal_path.as_os_str().to_os_string();
    name.push(".follow_sessions");
    PathBuf::from(name)
}

/// The primary's position a checkpoint's new file goes on from.
pub(crate) struct NewFile(Option<Behind>);

#[derive(Clone, Copy)]
struct Behind {
    pos: u64,
    /// The old file was the primary's there. Where it was not, [`take_up`]
    /// has yet to say what the primary's sessions have set.
    paired: bool,
}

impl Behind {
    fn place(self, wal: &mut WalFile) -> std::io::Result<()> {
        if self.paired {
            wal.append_followed(&[], self.pos)?;
        }
        wal.place_followed(self.pos)
    }
}

impl NewFile {
    pub(crate) fn behind(state: &ServerState, wal: &WalFile) -> Self {
        let path = state.wal_path.as_deref();
        let (true, Some(path)) = (crate::handles::is_follower(state), path) else {
            return Self(None);
        };
        let paired = wal.followed_pos().is_some();
        let pos = follow_log::asked_position(wal, path).filter(|p| *p > 0);
        Self(pos.map(|pos| Behind { pos, paired }))
    }

    /// Put the new file in the log's place. From there to [`Self::end`] it
    /// lacks the primary's sessions, and the position asks for a copy.
    /// Nothing that fails in front of the rename has touched the position.
    pub(crate) fn start(&self, wal: &mut WalFile, path: &Path, origin: u64) -> std::io::Result<()> {
        let Some(behind) = self.0 else {
            return wal.start_new_file(path, origin);
        };
        let next = NextFile::write(path, origin)?;
        wal.place_followed(0)?;
        wal.take_next_file(path, next).inspect_err(|_| {
            // the old log is still the primary's
            if let Err(e) = behind.place(wal) {
                eprintln!("spg-server: follower: following begins with a new copy: {e}");
            }
        })
    }

    /// Called behind the last one, with the sessions `here` of the primary.
    pub(crate) fn end(
        &self,
        engine: &Engine,
        here: &BTreeMap<u32, u32>,
        wal: &mut WalFile,
    ) -> std::io::Result<()> {
        let Some(behind) = self.0 else {
            return Ok(());
        };
        reached(Place::NewFile)?;
        let mut records = Vec::new();
        for (id, local) in here {
            if let Some(image) = engine.published_session_image(*local) {
                records.extend(encode_session_open(*id, &image)?);
            }
        }
        wal.append(&records)?;
        behind.place(wal)
    }
}

/// A start without `SPG_FOLLOW_OF` has recovered the log at `path`, whose
/// records end at `end`: what it writes ends the sessions in it.
pub(crate) fn keep(
    path: &Path,
    engine: &mut Engine,
    state: &ReplayState,
    end: usize,
) -> std::io::Result<()> {
    after_skip(path, state.origin.base, end)?;
    let Some((p0, from)) = followed_range(path)? else {
        return Ok(());
    };
    let mut bytes = (p0 + end.saturating_sub(from) as u64)
        .to_le_bytes()
        .to_vec();
    bytes.extend(encode_run_start()?);
    for id in state.open_sessions() {
        let image = engine.session_image_outside(id, None);
        bytes.extend(encode_session_open(id, &image)?);
    }
    crate::write_atomic(&beside(path), &bytes)
}

/// Recovery replayed the log at `path` from `base` to `end`. Where a saved
/// database let it skip the records that describe the primary's sessions,
/// the pair ends, so that [`take_up`] describes them again, from what an
/// earlier start kept; without that, following begins with a new copy.
/// Whether it skipped them.
pub(crate) fn after_skip(path: &Path, base: usize, end: usize) -> std::io::Result<bool> {
    // the sessions a log begins with stand directly in front of the range
    let Some((p0, from)) = followed_range(path)?.filter(|(_, from)| base > 0 && base >= *from)
    else {
        return Ok(false);
    };
    let pos = p0 + (end - from) as u64;
    if std::fs::read(beside(path)).is_ok_and(|kept| kept.starts_with(&pos.to_le_bytes())) {
        end_range(path, pos)?;
    } else {
        eprintln!(
            "spg-server: this start skipped log of the followed primary and has no record of \
             its sessions; following begins with a new copy"
        );
        position::ask_for_a_copy(path)?;
    }
    Ok(true)
}

/// Before following goes on behind records of this server's own: its log
/// says again what the primary's sessions have set, and is the primary's
/// from there on.
pub(super) fn take_up(
    state: &ServerState,
    wal: &Mutex<WalFile>,
    wal_path: &Path,
    replay: &mut ReplayState,
) -> std::io::Result<()> {
    debug_assert!(replay.between_statements());
    let mut here = follow_log::section();
    if follow_log::lock(wal)?.followed_pos().is_some() {
        return Ok(());
    }
    let (Some(pos), Ok(kept)) = (
        position::read_applied(wal_path).filter(|p| *p > 0),
        std::fs::read(beside(wal_path)),
    ) else {
        return Ok(());
    };
    let Some(records) = kept.strip_prefix(&pos.to_le_bytes()) else {
        return Ok(());
    };
    {
        let mut engine = crate::handles::write(state)
            .map_err(|_| std::io::Error::other("engine lock poisoned"))?;
        crate::wal_session::apply_records(records, &mut engine, replay)?;
    }
    here.clone_from(replay.mapped());
    let mut wal = follow_log::lock(wal)?;
    wal.append(records)?;
    wal.append_followed(&[], pos).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skip_without_the_sessions_asks_for_a_copy() {
        let path = crate::wal_file::followed::tests::empty_log("skip");
        std::fs::write(&path, b"preamble").unwrap();
        let after = |base, kept: Option<u64>| {
            position::write_applied(&path, 7).unwrap();
            position::write_pair(&path, (100, 8)).unwrap();
            if let Some(pos) = kept {
                std::fs::write(beside(&path), pos.to_le_bytes()).unwrap();
            }
            let skipped = after_skip(&path, base, 8).unwrap();
            let applied = position::read_applied(&path);
            (skipped, applied, position::read_pair(&path))
        };
        assert_eq!(after(0, None), (false, Some(7), Some((100, 8))));
        assert_eq!(after(8, None), (true, Some(0), None));
        assert_eq!(after(8, Some(100)), (true, Some(100), None));
        assert_eq!(after(8, Some(99)), (true, Some(0), None));
    }
}
