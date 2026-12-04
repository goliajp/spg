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
    /// What the current run's `VERSION` record named.
    version: Option<String>,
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

    pub(crate) fn run_started(&mut self) {
        self.version = None;
    }

    pub(crate) fn versioned(&mut self, payload: &[u8], frame_off: usize) -> std::io::Result<()> {
        let v = core::str::from_utf8(payload).map_err(|_| {
            std::io::Error::other(format!(
                "WAL version record at offset {frame_off}: not UTF-8"
            ))
        })?;
        self.version = Some(v.to_string());
        Ok(())
    }

    /// The record being replayed was written by a release before 9.2.0.
    pub(crate) fn older(&self) -> bool {
        self.tracked && self.version.is_none()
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
