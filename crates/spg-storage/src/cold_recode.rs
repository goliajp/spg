//! A cold row carried from one segment into a new one.

use alloc::vec::Vec;

use crate::segment::{NEW_SEGMENT_CODEC_VERSION, OwnedSegment, V4_SEGMENT_CODEC_VERSION};
use crate::{DataType, RangeKind, RangeSub, TableSchema};
use crate::{decode_row_body_dense, encode_row_body_dense};

/// `body`, read from `from`, as a new segment stores it. `None` when it is
/// not a row of `schema` at `from`'s version, or not provably one.
pub(crate) fn body_for_new_segment(
    body: Vec<u8>,
    from: &OwnedSegment,
    schema: &TableSchema,
) -> Option<Vec<u8>> {
    let (row, used) = decode_row_body_dense(&body, schema, from.codec_version()).ok()?;
    if used != body.len() {
        return None;
    }
    if from.codec_version() == NEW_SEGMENT_CODEC_VERSION {
        return Some(body);
    }
    let recoded = encode_row_body_dense(&row, schema);
    // a row frozen before a column was dropped still holds that cell, and can
    // read as a row of the right length; unchanged bytes lose nothing
    if recoded != body && !schema.dropped_columns.is_empty() {
        return None;
    }
    Some(recoded)
}

/// Whether `from` may hold a numeric in either of two layouts. Both were
/// written under the V4 magic: releases from catalog version 56 on put a form
/// byte before a numeric, earlier ones did not, and a row read in the wrong
/// layout can still come out at the right length.
pub(crate) fn numeric_layout_unknown(from: &OwnedSegment, schema: &TableSchema) -> bool {
    from.codec_version() == V4_SEGMENT_CODEC_VERSION
        && schema.columns.iter().any(|c| has_numeric_form_byte(c.ty))
}

/// Whether a cell of type `ty` holds numerics as `write_numeric` writes them.
/// A `numeric[]` does not: its elements carry flags of their own, the same in
/// every version.
fn has_numeric_form_byte(ty: DataType) -> bool {
    match ty {
        DataType::Numeric { .. } => true,
        DataType::Range(kind) | DataType::Multirange(kind) => {
            matches!(kind, RangeKind::Num | RangeKind::Sub(RangeSub::Numeric, _))
        }
        _ => false,
    }
}
