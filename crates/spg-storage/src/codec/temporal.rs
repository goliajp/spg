//! A DATE, TIMESTAMP or TIMESTAMPTZ cell of a dense row body. Since version
//! 160 its first byte says what follows: 0 the integer, 1 nothing, for the
//! all-zero value. Before that the cell is the integer alone, every one of
//! which is an ordinary value, so an all-zero one cannot be written.

use super::Cursor;
use crate::{DataType, Row, StorageError, Value};
use alloc::format;
use alloc::vec::Vec;

/// The first version that stores all-zero dates and timestamps.
pub(crate) const ALL_ZERO_VERSION: u8 = 160;

const FORM_INTEGER: u8 = 0;
const FORM_ALL_ZERO: u8 = 1;

pub(super) fn write_cell(out: &mut Vec<u8>, v: &Value<'_>, version: u8) {
    if version >= ALL_ZERO_VERSION {
        let zero = matches!(v, Value::ZeroDate | Value::ZeroTimestamp);
        out.push(if zero { FORM_ALL_ZERO } else { FORM_INTEGER });
    }
    match v {
        Value::Date(d) => out.extend_from_slice(&d.to_le_bytes()),
        Value::Timestamp(t) | Value::Timestamptz(t) => out.extend_from_slice(&t.to_le_bytes()),
        _ => assert!(version >= ALL_ZERO_VERSION, "{v:?} in version {version}"),
    }
}

/// [`write_cell`]'s length at the current version.
pub(super) const fn cell_len(v: &Value<'_>) -> usize {
    match v {
        Value::Date(_) => 1 + 4,
        Value::Timestamp(_) | Value::Timestamptz(_) => 1 + 8,
        _ => 1,
    }
}

impl Cursor<'_> {
    pub(super) fn read_temporal_cell(
        &mut self,
        ty: DataType,
    ) -> Result<Value<'static>, StorageError> {
        let date = matches!(ty, DataType::Date);
        if self.codec_version >= ALL_ZERO_VERSION {
            match self.read_u8()? {
                FORM_INTEGER => {}
                FORM_ALL_ZERO if date => return Ok(Value::ZeroDate),
                FORM_ALL_ZERO => return Ok(Value::ZeroTimestamp),
                other => {
                    return Err(StorageError::Corrupt(format!(
                        "unknown {ty} form byte {other}"
                    )));
                }
            }
        }
        if date {
            Ok(Value::Date(self.read_i32()?))
        } else {
            Ok(Value::Timestamp(self.read_i64()?))
        }
    }
}

/// Whether `v` is, or a range's bound is, an all-zero date or timestamp.
fn holds_all_zero(v: &Value<'_>) -> bool {
    let bound = |b: &Option<alloc::boxed::Box<Value<'static>>>| {
        b.as_ref().is_some_and(|b| holds_all_zero(b))
    };
    match v {
        Value::ZeroDate | Value::ZeroTimestamp => true,
        Value::Range { lower, upper, .. } => bound(lower) || bound(upper),
        Value::Multirange { ranges, .. } => {
            ranges.iter().any(|r| bound(&r.lower) || bound(&r.upper))
        }
        _ => false,
    }
}

/// Refuse a value `version` has no form for.
pub(super) fn check_storable(v: &Value<'_>, version: u8) -> Result<(), StorageError> {
    if version < ALL_ZERO_VERSION && holds_all_zero(v) {
        return Err(StorageError::Unsupported(format!(
            "format version {version} cannot store an all-zero date or timestamp"
        )));
    }
    Ok(())
}

/// Append `row`'s body as `version` laid it out.
///
/// # Errors
/// `Unsupported`, with nothing appended, for a value `version` has no form for.
pub(crate) fn encode_row_body_dense_at(
    row: &Row<'_>,
    schema: &crate::TableSchema,
    version: u8,
    out: &mut Vec<u8>,
) -> Result<(), StorageError> {
    for v in &row.values {
        check_storable(v, version)?;
    }
    super::encode_row_body(row, schema, &[], version, out);
    Ok(())
}
