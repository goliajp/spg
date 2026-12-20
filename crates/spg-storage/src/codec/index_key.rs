//! An index key's tagged form in a catalog image.

use super::temporal::ALL_ZERO_VERSION;
use super::{Cursor, write_str, write_u32};
use crate::{IndexKey, StorageError};
use alloc::format;
use alloc::vec::Vec;

// IndexKey wire format (v9):
//   tag 0 = Int  → [i64 LE]
//   tag 1 = Text → [u16 LE len + UTF-8 bytes] (via write_str / read_str)
//   tag 2 = Bool → [u8 0/1]
const INDEX_KEY_TAG_INT: u8 = 0;
const INDEX_KEY_TAG_TEXT: u8 = 1;
const INDEX_KEY_TAG_BOOL: u8 = 2;
/// v7.17.0 — `IndexKey::Uuid([u8; 16])`. Body = raw 16 bytes
/// (RFC 4122 byte order). Persisted only in FILE_VERSION 36+
/// catalogs.
const INDEX_KEY_TAG_UUID: u8 = 3;
/// r1039 — `IndexKey::Bytes`. Body = [u32 LE len][raw bytes].
/// Persisted only in FILE_VERSION 90+ catalogs.
const INDEX_KEY_TAG_BYTES: u8 = 4;
/// r1039 — `IndexKey::Numeric`. Body = [u8 class][u8 neg][i32 LE exp]
/// [u32 LE digit count][one byte per decimal digit, 0..=9, MSD first].
/// Persisted only in FILE_VERSION 90+ catalogs.
const INDEX_KEY_TAG_NUMERIC: u8 = 5;
/// v7.38.1 (L12) — `IndexKey::Null`, a NULL component inside a
/// composite key. No body. Persisted only inside tag-7 multi-index
/// payloads, FILE_VERSION 91+.
const INDEX_KEY_TAG_NULL: u8 = 6;
/// `IndexKey::ZeroDate` and `IndexKey::ZeroTimestamp`. No body.
/// `FILE_VERSION` 160+.
const INDEX_KEY_TAG_ZERO_DATE: u8 = 7;
const INDEX_KEY_TAG_ZERO_TIMESTAMP: u8 = 8;

/// Serialise an [`IndexKey`] using the v9 tagged codec. `read_index_key`
/// is the inverse. v8 catalogs never wrote index keys (`BTree` entries were
/// rebuilt from `Table::rows`), so this codec is v9+ only.
pub(crate) fn write_index_key(out: &mut Vec<u8>, key: &IndexKey, version: u8) {
    match key {
        IndexKey::ZeroDate | IndexKey::ZeroTimestamp => {
            assert!(version >= ALL_ZERO_VERSION, "{key:?} in version {version}");
            out.push(if matches!(key, IndexKey::ZeroDate) {
                INDEX_KEY_TAG_ZERO_DATE
            } else {
                INDEX_KEY_TAG_ZERO_TIMESTAMP
            });
        }
        IndexKey::Int(n) => {
            out.push(INDEX_KEY_TAG_INT);
            out.extend_from_slice(&n.to_le_bytes());
        }
        IndexKey::Text(s) => {
            out.push(INDEX_KEY_TAG_TEXT);
            write_str(out, s);
        }
        IndexKey::Bool(b) => {
            out.push(INDEX_KEY_TAG_BOOL);
            out.push(u8::from(*b));
        }
        IndexKey::Uuid(b) => {
            out.push(INDEX_KEY_TAG_UUID);
            out.extend_from_slice(&b[..]);
        }
        IndexKey::Bytes(b) => {
            out.push(INDEX_KEY_TAG_BYTES);
            write_u32(out, u32::try_from(b.len()).unwrap_or(u32::MAX));
            out.extend_from_slice(b);
        }
        IndexKey::Null => {
            out.push(INDEX_KEY_TAG_NULL);
        }
        IndexKey::Numeric(n) => {
            let (class, neg, exp) = n.parts();
            let digits = n.digits();
            out.push(INDEX_KEY_TAG_NUMERIC);
            out.push(class);
            out.push(u8::from(neg));
            out.extend_from_slice(&exp.to_le_bytes());
            write_u32(out, u32::try_from(digits.len()).unwrap_or(u32::MAX));
            out.extend_from_slice(&digits);
        }
    }
}

impl Cursor<'_> {
    /// Parse an [`IndexKey`] emitted by `write_index_key` (v9 tagged
    /// codec). Returns `StorageError::Corrupt` on unknown tag or
    /// truncated payload.
    pub(crate) fn read_index_key(&mut self) -> Result<IndexKey, StorageError> {
        let tag = self.read_u8()?;
        match tag {
            INDEX_KEY_TAG_INT => Ok(IndexKey::Int(self.read_i64()?)),
            INDEX_KEY_TAG_TEXT => Ok(IndexKey::Text(self.read_str()?)),
            INDEX_KEY_TAG_BOOL => Ok(IndexKey::Bool(self.read_u8()? != 0)),
            INDEX_KEY_TAG_UUID => {
                let s = self.take(16)?;
                let mut b = [0u8; 16];
                b.copy_from_slice(s);
                Ok(IndexKey::Uuid(b))
            }
            INDEX_KEY_TAG_BYTES => {
                let n = self.read_u32()? as usize;
                Ok(IndexKey::Bytes(self.read_bytes(n)?))
            }
            INDEX_KEY_TAG_NUMERIC => {
                let class = self.read_u8()?;
                let neg = self.read_u8()? != 0;
                let exp = self.read_i32()?;
                let n = self.read_u32()? as usize;
                let digits = self.read_bytes(n)?;
                // Rejected rather than trusted: a non-canonical key would
                // have an `Eq` and an `Ord` that disagree, and a B-tree
                // built on one cannot be searched.
                crate::NumericKey::from_parts(class, neg, exp, &digits)
                    .map(|k| IndexKey::Numeric(alloc::boxed::Box::new(k)))
                    .ok_or_else(|| StorageError::Corrupt("non-canonical numeric index key".into()))
            }
            INDEX_KEY_TAG_NULL => Ok(IndexKey::Null),
            INDEX_KEY_TAG_ZERO_DATE if self.codec_version >= ALL_ZERO_VERSION => {
                Ok(IndexKey::ZeroDate)
            }
            INDEX_KEY_TAG_ZERO_TIMESTAMP if self.codec_version >= ALL_ZERO_VERSION => {
                Ok(IndexKey::ZeroTimestamp)
            }
            other => Err(StorageError::Corrupt(format!(
                "unknown index key tag: {other}"
            ))),
        }
    }
}
