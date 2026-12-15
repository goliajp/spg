//! 9.2.0 — a transaction's row changes, addressed by key.
//!
//! What a log record carries so that replaying it reproduces the rows a
//! transaction committed, without re-running its statements. Re-running
//! them was the only way the server's log could say what a transaction
//! did, and a statement run again is a different statement: `now()`,
//! `random()`, a sequence, and above all the data a READ COMMITTED
//! statement read, are all whatever they are at replay.
//!
//! A change names its row by the table's replica identity — the primary
//! key, or a unique key over NOT NULL columns — and never by position or
//! `RowId`: positions move under vacuum, a cold-tier row has no `RowId`,
//! and a follower's or a subscriber's ids are its own. The values travel
//! in the checkpoint's value codec, so nothing is rendered to SQL and
//! parsed back.
//!
//! ## Layout
//!
//! `[u8 KEYED_REDO_VERSION][u8 FILE_VERSION][u32 tables]`, then per table
//! `[str table][u32 columns][str column×n][u32 key][u32 position×k]
//! [u32 changes]`, then per change `[u8 op]` and
//! - `0` insert: `[u32 n][value×n]`
//! - `1` update: `[u32 k][value×k]` (the old key) `[u32 n][value×n]`
//! - `2` delete: `[u32 k][value×k]`
//!
//! The column names ride along so that a reader with no catalog — the
//! logical decoder — can render the change for a subscriber.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{StorageError, Value, codec};

/// The layout version this module writes and reads.
const KEYED_REDO_VERSION: u8 = 1;

/// The first byte of a payload [`compress_payload`] packed: LZSS over a
/// plain payload.
const KEYED_REDO_LZSS: u8 = 0x81;

/// One row change of a committed transaction.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum KeyedChange {
    /// A row the transaction inserted and left in place.
    Insert { row: Vec<Value<'static>> },
    /// A row that existed before the transaction, found by its `key`,
    /// now holding `row`.
    Update {
        key: Vec<Value<'static>>,
        row: Vec<Value<'static>>,
    },
    /// A row that existed before the transaction, found by its `key`,
    /// and deleted by it.
    Delete { key: Vec<Value<'static>> },
}

/// The changes a transaction made to one table.
#[derive(Debug, Clone, PartialEq)]
pub struct TableChanges {
    /// The table's catalog key.
    pub table: String,
    /// Every column's name, in position order.
    pub columns: Vec<String>,
    /// Positions of the replica-identity columns; a key value lists them
    /// in this order.
    pub key: Vec<usize>,
    pub changes: Vec<KeyedChange>,
}

/// Encode `tables` as a record payload.
#[must_use]
pub fn encode_keyed_changes(tables: &[TableChanges]) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(KEYED_REDO_VERSION);
    out.push(crate::FILE_VERSION);
    write_len(&mut out, tables.len());
    for t in tables {
        codec::write_str(&mut out, &t.table);
        write_len(&mut out, t.columns.len());
        for c in &t.columns {
            codec::write_str(&mut out, c);
        }
        write_len(&mut out, t.key.len());
        for &p in &t.key {
            write_len(&mut out, p);
        }
        write_len(&mut out, t.changes.len());
        for c in &t.changes {
            match c {
                KeyedChange::Insert { row } => {
                    out.push(0);
                    write_values(&mut out, row);
                }
                KeyedChange::Update { key, row } => {
                    out.push(1);
                    write_values(&mut out, key);
                    write_values(&mut out, row);
                }
                KeyedChange::Delete { key } => {
                    out.push(2);
                    write_values(&mut out, key);
                }
            }
        }
    }
    out
}

/// `plain`, a payload of [`encode_keyed_changes`], LZSS-compressed, when
/// that makes it smaller.
#[must_use]
pub fn compress_payload(plain: &[u8]) -> Option<Vec<u8>> {
    let packed = spg_crypto::lzss::compress(plain);
    (packed.len() + 1 < plain.len()).then(|| {
        let mut out = Vec::with_capacity(1 + packed.len());
        out.push(KEYED_REDO_LZSS);
        out.extend_from_slice(&packed);
        out
    })
}

/// Decode a payload written by [`encode_keyed_changes`], or one
/// [`compress_payload`] packed.
///
/// # Errors
/// `Corrupt` for a truncated payload, an unknown layout version or op,
/// or bytes left over after the last table.
pub fn decode_keyed_changes(bytes: &[u8]) -> Result<Vec<TableChanges>, StorageError> {
    match bytes.split_first() {
        Some((&KEYED_REDO_LZSS, packed)) => {
            let plain = spg_crypto::lzss::decompress(packed).map_err(|e| {
                StorageError::Corrupt(alloc::format!("keyed redo: compressed payload: {e:?}"))
            })?;
            decode_plain(&plain)
        }
        _ => decode_plain(bytes),
    }
}

fn decode_plain(bytes: &[u8]) -> Result<Vec<TableChanges>, StorageError> {
    let mut cur = codec::Cursor::new(bytes);
    let version = cur.read_u8()?;
    if version != KEYED_REDO_VERSION {
        return Err(StorageError::Corrupt(alloc::format!(
            "keyed redo: unknown layout version {version}"
        )));
    }
    let file_version = cur.read_u8()?;
    let mut cur = cur.with_codec_version(file_version);
    let n_tables = cur.read_u32()? as usize;
    let mut tables = Vec::with_capacity(n_tables.min(1024));
    for _ in 0..n_tables {
        let table = cur.read_str()?;
        let n_cols = cur.read_u32()? as usize;
        let mut columns = Vec::with_capacity(n_cols.min(4096));
        for _ in 0..n_cols {
            columns.push(cur.read_str()?);
        }
        let n_key = cur.read_u32()? as usize;
        let mut key = Vec::with_capacity(n_key.min(64));
        for _ in 0..n_key {
            key.push(cur.read_u32()? as usize);
        }
        let n_changes = cur.read_u32()? as usize;
        let mut changes = Vec::with_capacity(n_changes.min(65_536));
        for _ in 0..n_changes {
            let op = cur.read_u8()?;
            changes.push(match op {
                0 => KeyedChange::Insert {
                    row: read_values(&mut cur)?,
                },
                1 => KeyedChange::Update {
                    key: read_values(&mut cur)?,
                    row: read_values(&mut cur)?,
                },
                2 => KeyedChange::Delete {
                    key: read_values(&mut cur)?,
                },
                other => {
                    return Err(StorageError::Corrupt(alloc::format!(
                        "keyed redo: unknown op {other} in table {table:?}"
                    )));
                }
            });
        }
        tables.push(TableChanges {
            table,
            columns,
            key,
            changes,
        });
    }
    if cur.pos != bytes.len() {
        return Err(StorageError::Corrupt(alloc::format!(
            "keyed redo: {} trailing bytes",
            bytes.len() - cur.pos
        )));
    }
    Ok(tables)
}

/// Named values, readable by every later release as a row's are.
#[must_use]
pub fn encode_named_values(values: &[(&str, &Value<'static>)]) -> Vec<u8> {
    let mut out = alloc::vec![crate::FILE_VERSION];
    write_len(&mut out, values.len());
    for (name, v) in values {
        codec::write_str(&mut out, name);
        write_tagged(&mut out, v);
    }
    out
}

/// Read [`encode_named_values`]' bytes back.
///
/// # Errors
/// `Corrupt` for a truncated payload or bytes left over after the last value.
pub fn decode_named_values(bytes: &[u8]) -> Result<Vec<(String, Value<'static>)>, StorageError> {
    let mut cur = codec::Cursor::new(bytes);
    let file_version = cur.read_u8()?;
    let mut cur = cur.with_codec_version(file_version);
    let n = cur.read_u32()? as usize;
    let mut values = Vec::with_capacity(n.min(4096));
    for _ in 0..n {
        values.push((cur.read_str()?, cur.read_value()?));
    }
    if cur.pos != bytes.len() {
        return Err(StorageError::Corrupt("named values: trailing bytes".into()));
    }
    Ok(values)
}

fn write_len(out: &mut Vec<u8>, n: usize) {
    codec::write_u32(
        out,
        u32::try_from(n).expect("a count in one transaction's changes fits in u32"),
    );
}

fn write_values(out: &mut Vec<u8>, values: &[Value<'static>]) {
    write_len(out, values.len());
    for v in values {
        write_tagged(out, v);
    }
}

fn write_tagged(out: &mut Vec<u8>, v: &Value<'static>) {
    match v {
        // under text's tag it would read back as text, and a value
        // stored as a table's row type is rewritten only as JSON
        Value::Json(s) => {
            out.push(codec::TYPED_BODY_TAG);
            codec::write_data_type(out, crate::DataType::Json);
            codec::write_str(out, s);
        }
        _ => codec::write_value(out, v),
    }
}

fn read_values(cur: &mut codec::Cursor<'_>) -> Result<Vec<Value<'static>>, StorageError> {
    let n = cur.read_u32()? as usize;
    let mut values = Vec::with_capacity(n.min(4096));
    for _ in 0..n {
        values.push(cur.read_value()?);
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::borrow::Cow;
    use alloc::vec;

    fn sample() -> Vec<TableChanges> {
        vec![TableChanges {
            table: "public.issues".into(),
            columns: vec!["id".into(), "title".into(), "n".into(), "j".into()],
            key: vec![0],
            changes: vec![
                KeyedChange::Insert {
                    row: vec![
                        Value::BigInt(1),
                        Value::Text(Cow::Owned("a".into())),
                        Value::Null,
                        Value::Json(Cow::Owned("{\"b\": 1}".into())),
                    ],
                },
                KeyedChange::Update {
                    key: vec![Value::BigInt(2)],
                    row: vec![
                        Value::BigInt(2),
                        Value::Text(Cow::Owned(String::from("\u{0}\u{ffff}"))),
                        Value::Int(7),
                    ],
                },
                KeyedChange::Delete {
                    key: vec![Value::BigInt(3)],
                },
            ],
        }]
    }

    #[test]
    fn a_payload_reads_back_as_written() {
        let tables = sample();
        let bytes = encode_keyed_changes(&tables);
        assert_eq!(decode_keyed_changes(&bytes).expect("decodes"), tables);
    }

    #[test]
    fn a_compressed_payload_reads_back_as_written() {
        let mut tables = sample();
        let long = Value::Text(Cow::Owned("abc ".repeat(200)));
        tables[0].changes.push(KeyedChange::Insert {
            row: vec![Value::BigInt(4), long, Value::Null, Value::Null],
        });
        let plain = encode_keyed_changes(&tables);
        let packed = compress_payload(&plain).expect("repeated text compresses");
        assert!(packed.len() < plain.len());
        assert_eq!(decode_keyed_changes(&packed).expect("decodes"), tables);
        assert!(decode_keyed_changes(&packed[..packed.len() - 1]).is_err());
    }

    #[test]
    fn a_truncated_payload_is_refused_at_every_cut() {
        let bytes = encode_keyed_changes(&sample());
        assert!(bytes.len() > 16, "the sample must be long enough to cut");
        for cut in 0..bytes.len() {
            assert!(
                decode_keyed_changes(&bytes[..cut]).is_err(),
                "a payload cut at {cut} of {} decoded",
                bytes.len()
            );
        }
    }

    #[test]
    fn trailing_bytes_are_refused() {
        let mut bytes = encode_keyed_changes(&sample());
        bytes.push(0);
        assert!(decode_keyed_changes(&bytes).is_err());
    }

    #[test]
    fn an_unknown_op_is_refused() {
        let mut bytes = encode_keyed_changes(&[TableChanges {
            table: "t".into(),
            columns: vec!["a".into()],
            key: vec![0],
            changes: vec![KeyedChange::Delete { key: vec![] }],
        }]);
        // The payload ends with the delete: its op byte, then a u32 0.
        let op = bytes.len() - 5;
        assert_eq!(bytes[op], 2, "the delete's op byte");
        bytes[op] = 9;
        assert!(decode_keyed_changes(&bytes).is_err());
    }
}
