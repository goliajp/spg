//! `ROW_CHANGES` records: a transaction's rows as `keyed_redo` payloads,
//! LZSS-compressed as a statement's text is when WAL compression is on.

use std::sync::atomic::Ordering::Relaxed;

use spg_storage::keyed_redo::{TableChanges, compress_payload, encode_keyed_changes};

use super::{WAL_V3_TYPE_ROW_CHANGES, encode_session_prefix};
use crate::observability::Metrics;
use crate::wal::encode_wal_v3_record;

/// The largest payload one `ROW_CHANGES` record carries; a transaction's
/// rows past it go in more records (a v3 frame cannot hold 1 GiB).
const ROW_CHANGES_CHUNK_BYTES: usize = 16 << 20;

/// `ROW_CHANGES` records for `tables`, each behind a prefix that puts it
/// inside `session`'s transaction; `metrics`, when given, counts their
/// bytes before and after compression, as the log's.
pub(crate) fn encode_row_changes(
    session: u32,
    tables: &[TableChanges],
    metrics: Option<&Metrics>,
) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    // One record for the whole transaction when it fits, which is nearly
    // always; a large one goes table by table, halving what does not fit.
    let (whole, plain) = payload(tables);
    if whole.len() <= ROW_CHANGES_CHUNK_BYTES {
        emit(session, &whole, plain, metrics, &mut out)?;
        return Ok(out);
    }
    for t in tables {
        encode_table_changes(session, t, metrics, &mut out)?;
    }
    Ok(out)
}

/// The payload of `tables`, compressed when WAL compression is on and it
/// pays, and the length it has uncompressed.
fn payload(tables: &[TableChanges]) -> (Vec<u8>, usize) {
    let plain = encode_keyed_changes(tables);
    let len = plain.len();
    if crate::wal::wal_compression_enabled() && len >= crate::wal::wal_compression_min_bytes() {
        return (compress_payload(&plain).unwrap_or(plain), len);
    }
    (plain, len)
}

fn emit(
    session: u32,
    payload: &[u8],
    plain: usize,
    metrics: Option<&Metrics>,
    out: &mut Vec<u8>,
) -> std::io::Result<()> {
    if let Some(m) = metrics {
        m.wal_bytes_uncompressed_in.fetch_add(plain as u64, Relaxed);
        m.wal_bytes_compressed_out
            .fetch_add(payload.len() as u64, Relaxed);
    }
    out.extend_from_slice(&encode_session_prefix(session, true)?);
    out.extend_from_slice(&encode_wal_v3_record(WAL_V3_TYPE_ROW_CHANGES, payload)?);
    Ok(())
}

fn encode_table_changes(
    session: u32,
    table: &TableChanges,
    metrics: Option<&Metrics>,
    out: &mut Vec<u8>,
) -> std::io::Result<()> {
    let (payload, plain) = payload(core::slice::from_ref(table));
    if payload.len() <= ROW_CHANGES_CHUNK_BYTES || table.changes.len() < 2 {
        return emit(session, &payload, plain, metrics, out);
    }
    let (front, back) = table.changes.split_at(table.changes.len() / 2);
    for half in [front, back] {
        let part = TableChanges {
            changes: half.to_vec(),
            ..table.clone()
        };
        encode_table_changes(session, &part, metrics, out)?;
    }
    Ok(())
}
