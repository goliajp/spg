//! An Execute on a suspended portal: the next batch of the rows its first
//! Execute kept, without running the statement again (PG cursor semantics).

use std::sync::Arc;

use super::{
    SuspendedRows, encode_data_row, encode_data_row_formats, send_command_complete, send_msg,
    wire_types,
};
use crate::ServerState;

/// Send up to `max_rows` (0: all) of what `susp` holds, then PortalSuspended,
/// or its CommandComplete once none is left; whether none is.
pub(super) fn next_batch(
    susp: &mut SuspendedRows,
    max_rows: usize,
    stream: &mut Vec<u8>,
    state: &Arc<ServerState>,
    tx_id: spg_engine::TxId,
) -> std::io::Result<bool> {
    let end = if max_rows == 0 {
        susp.rows.len()
    } else {
        (susp.cursor + max_rows).min(susp.rows.len())
    };
    let row_arena = bumpalo::Bump::new();
    let any_binary = susp.formats.iter().any(|&f| f == 1);
    let wires = if any_binary {
        wire_types(state, tx_id, &susp.columns)
    } else {
        Vec::new()
    };
    let (style, tz) = crate::handles::local(state)
        .map(|e| (e.render_style(), e.session_tz()))
        .unwrap_or((Default::default(), spg_engine::SessionTz::Utc));
    for row in &susp.rows[susp.cursor..end] {
        if any_binary {
            encode_data_row_formats(
                stream,
                &susp.columns,
                &wires,
                row,
                &susp.formats,
                &row_arena,
                &style,
                &tz,
            )?;
        } else {
            encode_data_row(stream, &susp.columns, row, &row_arena, &style, &tz)?;
        }
    }
    susp.cursor = end;
    if end < susp.rows.len() {
        send_msg(stream, b's', &[])?;
        return Ok(false);
    }
    // the verb-correct tag captured at suspend time: a RETURNING DML is
    // tagged `INSERT 0 n` / `MERGE n`, not `SELECT n`
    send_command_complete(stream, &susp.tag)?;
    Ok(true)
}
