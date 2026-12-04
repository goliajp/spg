//! The synced mark: a record saying every byte of its chunk before it is
//! on disk. A group-commit batch is one write and one sync; until the sync
//! returns, a power loss can persist the batch's pages in any order and
//! leave a hole in front of records that did land. None of the batch was
//! acknowledged, so damage there is a torn tail. Only a mark after a
//! failing record proves the record was synced, and only then is the
//! failure corruption.
//!
//! A mark heads every batch, naming the chunk length the previous sync
//! made durable. One is synced on its own when a chunk is opened for
//! writing, so a chunk this release writes has a durable mark before any
//! batch, and one seals a chunk before rotation moves on. A chunk with no
//! mark before a failing record was written by an earlier release, which
//! left no boundary: there, any intact record after it is the proof.
//!
//! The payload is the mark's own offset in its chunk, and a mark counts
//! only where it says it is: a copy inside some record's payload (bytes a
//! user stored) names another offset.

use std::fs::File;
use std::io::Write;

use crate::{
    WAL_V2_SENTINEL, WAL_V3_FLAG, WAL_V4_NO_CLOCK, WAL_V6_FLAG, encode_v6_framed, wal_sync_data,
};

/// The record type. It takes no LSN; readers of the log never see it.
pub(crate) const SYNCED: u8 = 0x17;

/// The mark for a chunk whose first `at` bytes are durable.
pub(crate) fn mark(at: u64) -> Vec<u8> {
    encode_v6_framed(SYNCED, &at.to_le_bytes(), 0, 0, WAL_V4_NO_CLOCK)
}

/// Is there a mark at `at` in `b` that names `at`?
pub(crate) fn mark_at(b: &[u8], at: usize) -> bool {
    if b.len() - at < 9 {
        return false;
    }
    let raw = u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let flags = WAL_V2_SENTINEL | WAL_V3_FLAG | WAL_V6_FLAG;
    if raw & flags != flags || raw & !flags != 8 || b[at + 8] != SYNCED {
        return false;
    }
    match crate::wal_parse::parse_v6_record_body(b, at, 8) {
        Ok((view, _)) => view.payload == (at as u64).to_le_bytes(),
        Err(_) => false,
    }
}

/// A chunk open for appending, and how much of it is durable.
#[derive(Debug)]
pub(crate) struct WalFile {
    file: File,
    synced: u64,
}

impl WalFile {
    /// Take over `file`, `len` bytes long, and sync a mark at its end.
    /// What a crashed process left in the page cache is synced first: a
    /// mark that reached the disk ahead of it would vouch for bytes that
    /// had not.
    pub(crate) fn open(mut file: File, len: u64) -> std::io::Result<Self> {
        if len > 0 {
            wal_sync_data(&mut file)?;
        }
        let mut f = Self { file, synced: len };
        f.write_synced(&[])?;
        Ok(f)
    }

    /// Append `batch` behind a mark and sync; the bytes written.
    pub(crate) fn write_synced(&mut self, batch: &[u8]) -> std::io::Result<u64> {
        let mut out = mark(self.synced);
        out.extend_from_slice(batch);
        self.file.write_all(&out)?;
        wal_sync_data(&mut self.file)?;
        self.synced += out.len() as u64;
        Ok(out.len() as u64)
    }
}
