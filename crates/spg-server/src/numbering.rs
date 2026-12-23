//! 9.2.0 — which rule a database's objects are numbered by.
//!
//! A database 9.2.0 starts numbers its objects from a counter; one an
//! earlier release wrote is renumbered, once recovered, by the rule that
//! release reported (`Engine::renumber_legacy_oids`). A snapshot says which
//! it is by its version. A database that never wrote one — every database
//! that was never checkpointed — has only its log, and was read as the new
//! kind: upgrading moved every OID it had (a table from 16384 to 1000001,
//! an enum type from 50001 to 1000004), under every client that caches
//! them. So the first log of a new database now begins with a record that
//! says so, and a log that begins otherwise is an older release's.

use std::io::Read;
use std::path::Path;

use crate::wal_file::{WAL_V3_TYPE_ORIGIN, WalFile};

/// The first record of a new database's first WAL file; no payload.
pub(crate) const WAL_V3_TYPE_NUMBERING: u8 = 0x0E;

/// Whether the log at `path` is one this release started: absent, empty,
/// or beginning with the numbering record (or with a checkpoint's origin,
/// which only a snapshot-backed database has).
pub(crate) fn log_is_numbered(path: Option<&Path>) -> std::io::Result<bool> {
    let Some(path) = path.filter(|p| p.exists()) else {
        return Ok(true);
    };
    let mut head = Vec::with_capacity(32);
    std::fs::File::open(path)?.take(32).read_to_end(&mut head)?;
    Ok(match crate::wal::next_record(&head) {
        Ok(Some(rec)) => matches!(rec.tag, Some(WAL_V3_TYPE_NUMBERING | WAL_V3_TYPE_ORIGIN)),
        _ => head.iter().all(|b| *b == 0),
    })
}

/// Whether `log`, or its first 9 bytes, starts with a record a release
/// before 9.2.0 wrote. This one starts a log, a checkpoint's next file and a
/// follower's copy of its primary's each with a kind that release has not.
fn begins_older(log: &[u8]) -> bool {
    match first_record(log) {
        First::Nothing => false,
        First::Unframed => true,
        First::Kind(kind) => ![
            WAL_V3_TYPE_NUMBERING,
            WAL_V3_TYPE_ORIGIN,
            WAL_V3_TYPE_VERSION,
            crate::wal_session::WAL_V3_TYPE_RUN_START,
        ]
        .contains(&kind),
    }
}

/// How a log, or its first 9 bytes, starts.
enum First {
    /// Empty, or preallocated zeros.
    Nothing,
    /// A record without a kind: a statement's text.
    Unframed,
    /// A record of a kind of its own (`wal::next_record`).
    Kind(u8),
}

fn first_record(log: &[u8]) -> First {
    match log {
        [] | [0, 0, 0, 0, ..] => First::Nothing,
        [_, _, _, 0xC0..=0xFF, _, _, _, _, kind, ..] => First::Kind(*kind),
        _ => First::Unframed,
    }
}

/// [`begins_older`] of the file at `path`.
fn file_begins_older(path: &Path) -> std::io::Result<bool> {
    let mut head = Vec::with_capacity(9);
    std::fs::File::open(path)?.take(9).read_to_end(&mut head)?;
    Ok(begins_older(&head))
}

/// A follower does not replay the log an older release left it at `path`,
/// of which `log` is what a snapshot does not hold yet: its primary's
/// transactions may be open at the end, so it could not fold the log into a
/// snapshot, and a statement of it that fails here would only be quarantined.
///
/// How the file starts tells whose it is. `log` may start anywhere in it:
/// this release's own log with a record 9.1.0 wrote too (a durability
/// marker), an older one with nothing or this release's sessions left.
pub(crate) fn refuse_followed(log: &[u8], path: &Path) -> std::io::Result<()> {
    let older_left = match first_record(log) {
        First::Nothing => false,
        First::Unframed => true,
        // the kinds 9.1.0 wrote
        First::Kind(kind) => (0x01..=0x05).contains(&kind),
    };
    if !older_left || !file_begins_older(path)? {
        return Ok(());
    }
    Err(std::io::Error::other(format!(
        "the log {} was written by a release before 9.2.0, and this server is started as a \
         follower (SPG_FOLLOW_OF), which does not replay such a log. Nothing was changed. \
         Either make a new base copy: upgrade the primary, move this server's data files away \
         and start it again, and it copies the whole database from the primary, cannot be read \
         until that is done, and loses nothing the primary has. Or start it once without \
         SPG_FOLLOW_OF and with a database file: it replays the log, and can be stopped and \
         follow the primary again. \
         Write nothing to it in between: the primary never has what is written then, and the \
         two differ from there on until a new base copy is made",
        path.display()
    )))
}

/// A copy of the database is not sent while the log holds an older release's
/// statements: a follower or a subscriber would read them as this one's.
pub(crate) fn refuse_to_send_older(state: &crate::ServerState) -> std::io::Result<()> {
    let Some(path) = state.wal_path.as_deref() else {
        return Ok(());
    };
    if !file_begins_older(path)? {
        return Ok(());
    }
    let way_on = if state.db_path.is_some() {
        "(this server was started with SPG_REPLAY_UPTO, or a checkpoint has not finished). Run \
         CHECKPOINT on this server and it is served when it connects again; the records past \
         SPG_REPLAY_UPTO are gone from the log then"
    } else {
        "and this server has no database file to checkpoint them into. Start it with one, on \
         the same log, and it is served when it connects again"
    };
    Err(std::io::Error::other(format!(
        "a follower or subscriber was refused: the log {} holds statements a release before \
         9.2.0 wrote {way_on}",
        path.display()
    )))
}

/// What a run's first write is preceded by: its RUN_START and the release
/// writing it, and in front of those, in a log with nothing in it yet,
/// the numbering record.
pub(crate) fn run_prefix(wal: &WalFile) -> std::io::Result<Vec<u8>> {
    let mut prefix = Vec::new();
    if wal.end_offset() == 0 && wal.origin() == 0 {
        prefix = crate::wal::encode_wal_v3_record(WAL_V3_TYPE_NUMBERING, &[])?;
    }
    prefix.extend_from_slice(&crate::wal_session::encode_run_start()?);
    prefix.extend_from_slice(&version_record()?);
    Ok(prefix)
}

/// Which release wrote the records after it, up to the next `RUN_START`:
/// its version, as text. Written at the start of each run and of each
/// file a checkpoint starts. A run without one was written by a release
/// before 9.2.0.
pub(crate) const WAL_V3_TYPE_VERSION: u8 = 0x11;

pub(crate) fn version_record() -> std::io::Result<Vec<u8>> {
    crate::wal::encode_wal_v3_record(WAL_V3_TYPE_VERSION, env!("CARGO_PKG_VERSION").as_bytes())
}

/// Recovery's view of which release wrote the run it is replaying.
///
/// A release before 9.2.0 ran some statements otherwise than this one (a
/// call of a built-in's name went to the built-in) and refused less: what
/// it logged replays as it ran there, and a statement of its that still
/// fails stops the start instead of being skipped, which would lose rows
/// a client was told were committed.
#[derive(Default)]
pub(crate) struct Writer {
    /// The log is this server's own, not a stream it follows.
    tracked: bool,
    /// A record no release before 9.2.0 writes was seen: a `VERSION`, a
    /// `RUN_START` or a statement's `SESSION` prefix. Such a release
    /// refuses a log holding one, so it wrote nothing after it.
    this_release: bool,
    /// A statement of an older release's run was replayed.
    pub(crate) replayed_older: bool,
}

impl Writer {
    pub(crate) fn tracked() -> Self {
        Self {
            tracked: true,
            ..Self::default()
        }
    }

    /// A record only this release writes was replayed.
    pub(crate) fn this_release(&mut self) {
        self.this_release = true;
    }

    /// The record being replayed was written by a release before 9.2.0.
    pub(crate) fn older(&self) -> bool {
        self.tracked && !self.this_release
    }

    /// What stops a start at an older release's statement that fails here.
    pub(crate) fn refusal(
        sql: &str,
        frame_off: usize,
        e: &dyn core::fmt::Display,
    ) -> std::io::Error {
        std::io::Error::other(format!(
            "WAL replay stopped at offset {frame_off}: {sql:?}, written by a release before \
             9.2.0, fails on this one: {e}. Nothing was changed; start the release that wrote \
             it, run CHECKPOINT, then upgrade"
        ))
    }
}

#[cfg(test)]
mod tests;
