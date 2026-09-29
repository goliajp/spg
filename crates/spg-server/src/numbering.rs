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

/// What a run's first write is preceded by: its RUN_START, and in front
/// of that, in a log with nothing in it yet, the numbering record.
pub(crate) fn run_prefix(wal: &WalFile) -> std::io::Result<Vec<u8>> {
    let mut prefix = Vec::new();
    if wal.end_offset() == 0 && wal.origin() == 0 {
        prefix = crate::wal::encode_wal_v3_record(WAL_V3_TYPE_NUMBERING, &[])?;
    }
    prefix.extend_from_slice(&crate::wal_session::encode_run_start()?);
    Ok(prefix)
}
