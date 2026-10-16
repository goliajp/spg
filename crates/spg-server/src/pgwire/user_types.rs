//! A result column of a user type: the oid its RowDescription names, and
//! its value in the binary format.

use spg_storage::ColumnSchema;

use super::encode_binary_cell;
use crate::ServerState;

/// The user type OIDs `cols` name (see `Engine::enum_type_oids`), asking
/// the engine only when a column is of a user type.
pub(super) fn enum_oids(
    state: &ServerState,
    tx_id: spg_engine::TxId,
    cols: &[ColumnSchema],
) -> Vec<u32> {
    if !cols.iter().any(has_user_type) {
        return Vec::new();
    }
    crate::handles::read(state).map_or_else(
        |_| Vec::new(),
        |mut e| e.seeing_tx(tx_id, |e| e.enum_type_oids(cols)),
    )
}

fn has_user_type(c: &ColumnSchema) -> bool {
    c.user_enum_type.is_some()
        || c.user_domain_type.is_some()
        || c.user_composite_type.is_some()
        || c.record_fields.is_some()
}

/// Each column's type on the wire, where the catalog knows better than the
/// stored type; empty when no column is of a user type.
pub(super) fn wire_types(
    state: &ServerState,
    tx_id: spg_engine::TxId,
    cols: &[ColumnSchema],
) -> Vec<Option<spg_engine::WireType>> {
    if !cols.iter().any(has_user_type) {
        return Vec::new();
    }
    crate::handles::read(state).map_or_else(
        |_| Vec::new(),
        |mut e| e.seeing_tx(tx_id, |e| e.wire_types(cols)),
    )
}

/// A value laid out by its wire type, in the binary format: an array's
/// header names its elements' type, a record each field's.
pub(super) fn encode_binary_node(
    out: &mut Vec<u8>,
    node: Option<&spg_engine::WireNode>,
) -> Result<(), String> {
    use spg_engine::WireNode as N;
    let Some(node) = node else {
        out.extend_from_slice(&(-1i32).to_be_bytes());
        return Ok(());
    };
    let mut body = Vec::new();
    match node {
        N::Leaf(v, ty) => return encode_binary_cell(out, v, *ty),
        N::Array { elem_oid, items } => {
            let has_null = items.iter().any(Option::is_none);
            for x in [1, i32::from(has_null)] {
                body.extend_from_slice(&x.to_be_bytes());
            }
            body.extend_from_slice(&elem_oid.to_be_bytes());
            for x in [i32::try_from(items.len()).unwrap_or(i32::MAX), 1] {
                body.extend_from_slice(&x.to_be_bytes());
            }
            for item in items {
                encode_binary_node(&mut body, item.as_ref())?;
            }
        }
        N::Record(fields) => {
            body.extend_from_slice(
                &i32::try_from(fields.len())
                    .unwrap_or(i32::MAX)
                    .to_be_bytes(),
            );
            for (oid, f) in fields {
                body.extend_from_slice(&oid.to_be_bytes());
                encode_binary_node(&mut body, f.as_ref())?;
            }
        }
        _ => {
            return Err(String::from(
                "binary result format not implemented for this shape",
            ));
        }
    }
    out.extend_from_slice(&i32::try_from(body.len()).unwrap_or(i32::MAX).to_be_bytes());
    out.extend_from_slice(&body);
    Ok(())
}
