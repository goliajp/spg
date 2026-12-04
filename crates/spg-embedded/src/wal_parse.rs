//! Checking WAL records before replay: the checksum every framing from
//! v2 on carries, and telling a torn tail (the last record of a chunk
//! left incomplete by a crash) from corruption in the middle of a chunk,
//! which must stop the open instead of silently dropping what follows.

use std::fs::OpenOptions;
use std::path::Path;

use spg_engine::EngineError;

use crate::{
    WAL_V2_SENTINEL, WAL_V3_FLAG, WAL_V3_TYPE_AUTO_COMMIT_SQL, WAL_V3_TYPE_DURABILITY_CHECKPOINT,
    WAL_V4_EXTRA_HEADER, WAL_V4_TYPE_AUTO_COMMIT_SQL, WAL_V4_TYPE_CHECKPOINT_MARKER,
    WAL_V4_TYPE_TX_COMMIT_SQL, WAL_V5_TYPE_ROW_REDO, WAL_V6_BLAKE3_LEN, WAL_V6_EXTRA_HEADER,
    WAL_V6_FLAG, WAL_V6_HASH_SCHEME_BLAKE3, WAL_V6_HASH_SCHEME_CRC32C, io_err,
    wal_scan::parse_wal_prefix,
};

/// A record that fails with intact records after it.
#[derive(Debug)]
pub(crate) struct Damage {
    /// Offset of the failing record.
    pub(crate) at: usize,
    /// Offset of the first intact record after it.
    pub(crate) next: usize,
    pub(crate) msg: String,
}

/// Bytes a v3-envelope record of `type_byte` spans after its type byte,
/// `None` for a type this release does not know.
fn v3_body_len(type_byte: u8, rec_len: usize) -> Option<usize> {
    match type_byte {
        WAL_V3_TYPE_AUTO_COMMIT_SQL
        | WAL_V3_TYPE_DURABILITY_CHECKPOINT
        | WAL_V4_TYPE_CHECKPOINT_MARKER => Some(rec_len),
        WAL_V4_TYPE_AUTO_COMMIT_SQL | WAL_V4_TYPE_TX_COMMIT_SQL | WAL_V5_TYPE_ROW_REDO => {
            Some(WAL_V4_EXTRA_HEADER + rec_len)
        }
        _ => None,
    }
}

/// What is wrong with the v1 to v5 record at `cur`, `None` if it is
/// complete and its checksum holds. v1 records carry no checksum; a v3
/// record of a type this release does not know is left to the caller,
/// which reports the type.
fn legacy_problem(b: &[u8], cur: usize) -> Option<String> {
    let rest = &b[cur..];
    if rest.len() < 4 {
        return Some("incomplete header".into());
    }
    let raw = u32::from_le_bytes(rest[..4].try_into().unwrap());
    if raw & WAL_V2_SENTINEL == 0 {
        let len = raw as usize;
        return (rest.len() < 4 + len).then(|| "incomplete record".into());
    }
    // the checksum covers the payload in v2, the type byte and body from v3 on
    let covered = if raw & WAL_V3_FLAG == 0 {
        (raw & !WAL_V2_SENTINEL) as usize
    } else {
        if rest.len() < 9 {
            return Some("incomplete header".into());
        }
        let rec_len = (raw & !(WAL_V2_SENTINEL | WAL_V3_FLAG)) as usize;
        1 + v3_body_len(rest[8], rec_len)?
    };
    if rest.len() < 8 + covered {
        return Some("incomplete record".into());
    }
    let stored = u32::from_le_bytes(rest[4..8].try_into().unwrap());
    let computed = spg_crypto::crc32::crc32(&rest[8..8 + covered]);
    (computed != stored)
        .then(|| format!("CRC32 mismatch (stored {stored:#010x}, computed {computed:#010x})"))
}

/// Is there a complete record at `at` whose checksum holds? v1 records
/// and empty v2 records prove nothing: zeroed bytes pass as either.
fn intact_at(b: &[u8], at: usize) -> bool {
    if b.len() - at < 9 {
        return false;
    }
    let raw = u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    if raw & WAL_V2_SENTINEL == 0 {
        return false;
    }
    if raw & WAL_V3_FLAG == 0 {
        return raw & !WAL_V2_SENTINEL != 0 && legacy_problem(b, at).is_none();
    }
    if raw & WAL_V6_FLAG != 0 {
        let rec_len = (raw & !(WAL_V2_SENTINEL | WAL_V3_FLAG | WAL_V6_FLAG)) as usize;
        return parse_v6_record_body(b, at, rec_len).is_ok();
    }
    v3_body_len(b[at + 8], 0).is_some() && legacy_problem(b, at).is_none()
}

/// The record at `cur` failed with `problem`. With nothing after it
/// proving it was synced, it is a torn tail and the caller keeps the
/// records before it; otherwise it is corruption, and dropping the rest
/// of the chunk would lose committed data silently. Past a synced mark
/// (`marked`) only a later mark is proof; in a chunk an earlier release
/// wrote, any intact record is.
pub(crate) fn torn_or_corrupt(
    b: &[u8],
    cur: usize,
    problem: &str,
    marked: bool,
) -> Result<(), Damage> {
    let proves = |at: usize| {
        if marked {
            crate::wal_synced::mark_at(b, at)
        } else {
            intact_at(b, at)
        }
    };
    match (cur + 1..b.len()).find(|&at| proves(at)) {
        None => Ok(()),
        Some(next) => Err(Damage {
            at: cur,
            next,
            msg: format!(
                "WAL corrupt: the record at offset {cur} fails ({problem}) but an intact record \
                 follows at offset {next}; refusing to drop the records after it"
            ),
        }),
    }
}

/// Did the release that wrote this unmarked chunk reopen it past `cur`?
/// Every open that replayed records checkpointed, so an intact
/// checkpoint marker after `cur` says so.
pub(crate) fn reopened_after(b: &[u8], cur: usize) -> bool {
    (cur + 1..b.len()).any(|at| intact_at(b, at) && b[at + 8] == WAL_V4_TYPE_CHECKPOINT_MARKER)
}

/// Check the v1 to v5 record at `cur` before it is replayed: `Ok(true)`
/// when it is intact, `Ok(false)` at a torn tail.
pub(crate) fn legacy_record_ok(b: &[u8], cur: usize, marked: bool) -> Result<bool, Damage> {
    match legacy_problem(b, cur) {
        None => Ok(true),
        Some(problem) => torn_or_corrupt(b, cur, &problem, marked).map(|()| false),
    }
}

/// Cut a torn tail off the chunk at `path`, the one new commits are
/// appended to: left in place, the torn bytes would sit between the
/// records before the crash and those after it, and the next open
/// would stop at them.
pub(crate) fn drop_torn_tail(path: &Path) -> Result<(), EngineError> {
    let bytes = std::fs::read(path).map_err(io_err)?;
    let (_, intact) = parse_wal_prefix(&bytes)
        .map_err(|m| EngineError::Storage(spg_storage::StorageError::Corrupt(m)))?;
    if intact < bytes.len() {
        let f = OpenOptions::new().write(true).open(path).map_err(io_err)?;
        f.set_len(intact as u64).map_err(io_err)?;
        f.sync_all().map_err(io_err)?;
    }
    Ok(())
}

/// v7.37.13 (A1.2) — parsed view of a v6 record body. Returned by
/// [`parse_v6_record_body`] for use by both the replay loop and the
/// public `parse_wal_records` iterator. The caller has already
/// validated CRC, so all bytes here are trusted.
#[derive(Debug)]
pub(crate) struct V6RecordView<'a> {
    pub(crate) type_byte: u8,
    pub(crate) prev_lsn: u64,
    pub(crate) commit_lsn: u64,
    pub(crate) commit_unix_us: i64,
    pub(crate) payload: &'a [u8],
}

/// v7.37.13 (A1.2 + A1.3 + A1.6) — decode one v6 record from the
/// raw byte stream at offset `cur`. On success returns the parsed
/// view + the total number of bytes consumed (including the 8-byte
/// frame header). Errors on:
///   - truncated header / body (short record)
///   - CRC mismatch (= corruption / bit flip)
///   - unknown hash_scheme
///   - BLAKE3 mismatch (if scheme=BLAKE3 and payload digest differs)
pub(crate) fn parse_v6_record_body<'a>(
    wal_bytes: &'a [u8],
    cur: usize,
    rec_len: usize,
) -> Result<(V6RecordView<'a>, usize), String> {
    // After the 4-byte length header and 4-byte CRC:
    //   1 type + 8 prev + 8 lsn + 8 ts + 1 scheme + [32 blake3] + payload
    let min_body = 1 + WAL_V6_EXTRA_HEADER + rec_len;
    if wal_bytes.len() < cur + 4 + 4 + min_body {
        return Err(format!(
            "WAL parse: v6 record at offset {cur} truncated header"
        ));
    }
    let stored_crc = u32::from_le_bytes(wal_bytes[cur + 4..cur + 8].try_into().unwrap());
    let body_start = cur + 8;
    let type_byte = wal_bytes[body_start];
    let prev_lsn = u64::from_le_bytes(
        wal_bytes[body_start + 1..body_start + 9]
            .try_into()
            .unwrap(),
    );
    let commit_lsn = u64::from_le_bytes(
        wal_bytes[body_start + 9..body_start + 17]
            .try_into()
            .unwrap(),
    );
    let commit_unix_us = i64::from_le_bytes(
        wal_bytes[body_start + 17..body_start + 25]
            .try_into()
            .unwrap(),
    );
    let scheme = wal_bytes[body_start + 25];
    let (blake3_extra, blake3_slice) = if scheme == WAL_V6_HASH_SCHEME_BLAKE3 {
        let start = body_start + 26;
        let end = start + WAL_V6_BLAKE3_LEN;
        if wal_bytes.len() < end + rec_len {
            return Err(format!(
                "WAL parse: v6 BLAKE3 record at offset {cur} truncated"
            ));
        }
        (WAL_V6_BLAKE3_LEN, Some(&wal_bytes[start..end]))
    } else if scheme == WAL_V6_HASH_SCHEME_CRC32C {
        (0usize, None)
    } else {
        return Err(format!(
            "WAL parse: v6 record at offset {cur} has unknown hash_scheme {scheme:#04x}"
        ));
    };
    let payload_start = body_start + 26 + blake3_extra;
    let payload_end = payload_start + rec_len;
    if wal_bytes.len() < payload_end {
        return Err(format!(
            "WAL parse: v6 record at offset {cur} truncated payload"
        ));
    }
    let body_end = payload_end;
    let body = &wal_bytes[body_start..body_end];
    let computed_crc = spg_crypto::crc32c::crc32c(body);
    if computed_crc != stored_crc {
        return Err(format!(
            "WAL parse: v6 CRC32C mismatch at offset {cur} (stored {stored_crc:#010x}, \
             computed {computed_crc:#010x}) — record corrupted by bit flip or torn write"
        ));
    }
    let payload = &wal_bytes[payload_start..payload_end];
    if let Some(blake3_bytes) = blake3_slice {
        let computed_b3 = spg_crypto::hash(payload);
        if computed_b3.as_slice() != blake3_bytes {
            return Err(format!(
                "WAL parse: v6 BLAKE3 mismatch at offset {cur} (payload digest differs)"
            ));
        }
    }
    let total = 4 + 4 + 1 + WAL_V6_EXTRA_HEADER + blake3_extra + rec_len;
    Ok((
        V6RecordView {
            type_byte,
            prev_lsn,
            commit_lsn,
            commit_unix_us,
            payload,
        },
        total,
    ))
}
