//! A cold row carried from one segment into a new one.

use alloc::format;
use alloc::vec::Vec;

use crate::segment::{NEW_SEGMENT_CODEC_VERSION, OwnedSegment};
use crate::{StorageError, TableSchema, decode_row_body_dense, encode_row_body_dense};

/// `body`, read from `from`, as a new segment stores it.
///
/// # Errors
/// `Corrupt` when `body` is not exactly one row of `schema` at `from`'s version.
pub(crate) fn body_for_new_segment(
    body: Vec<u8>,
    from: &OwnedSegment,
    schema: &TableSchema,
) -> Result<Vec<u8>, StorageError> {
    let (row, used) = decode_row_body_dense(&body, schema, from.codec_version())?;
    if used != body.len() {
        return Err(StorageError::Corrupt(format!(
            "cold row of {:?}: {used} of its {} bytes are the row",
            schema.name,
            body.len()
        )));
    }
    if from.codec_version() == NEW_SEGMENT_CODEC_VERSION {
        return Ok(body);
    }
    Ok(encode_row_body_dense(&row, schema))
}
