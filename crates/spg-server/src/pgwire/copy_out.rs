//! `COPY … TO STDOUT`'s output: every line is written before the first
//! message goes, so a cell no PostgreSQL client may read leaves the error
//! alone on the wire.

use std::sync::Arc;

use spg_engine::copy::{CopyToEncoder, copy_cell_text};
use spg_storage::{ColumnSchema, Row, Value};

use super::zero_dates::{check, row_error};
use super::{send_command_complete, send_engine_error, send_msg};
use crate::ServerState;
use crate::mysqlwire::ReadWrite;

/// The CopyOutResponse, the lines of `rows` and CopyDone, or only the
/// ErrorResponse of the first cell that is or holds an all-zero date.
pub(super) fn send(
    stream: &mut dyn ReadWrite,
    state: &Arc<ServerState>,
    encoder: &CopyToEncoder,
    names: &[String],
    columns: &[ColumnSchema],
    rows: &[Row<'static>],
    header: bool,
) -> std::io::Result<()> {
    let (style, tz) = crate::handles::local(state)
        .map(|e| (e.render_style(), e.session_tz()))
        .map_err(|_| std::io::Error::other("engine rwlock poisoned"))?;
    let mut out = Vec::new();
    let line = |out: &mut Vec<u8>, cells: &[Option<String>]| {
        let mut line = encoder.encode(cells);
        line.push('\n');
        send_msg(out, b'd', line.as_bytes())
    };
    if header {
        let header: Vec<Option<String>> = names.iter().cloned().map(Some).collect();
        line(&mut out, &header)?;
    }
    let mut cells = Vec::with_capacity(columns.len());
    for row in rows {
        cells.clear();
        for (i, v) in row.values.iter().enumerate() {
            let col = columns.get(i);
            if matches!(
                v,
                Value::Composite(_)
                    | Value::RecordArray(_)
                    | Value::ZeroDate
                    | Value::ZeroTimestamp
            ) && let Err(e) = check(v, col)
            {
                return send_engine_error(stream, &row_error(e));
            }
            cells.push(copy_cell_text(v, col.map(|c| c.ty), &style, &tz));
        }
        line(&mut out, &cells)?;
    }
    // CopyOutResponse 'H' body, same layout as CopyInResponse
    let col_count = columns.len();
    let mut body = Vec::with_capacity(3 + col_count * 2);
    body.push(0);
    body.extend_from_slice(&u16::try_from(col_count).unwrap_or(0).to_be_bytes());
    for _ in 0..col_count {
        body.extend_from_slice(&0u16.to_be_bytes());
    }
    send_msg(stream, b'H', &body)?;
    stream.write_all(&out)?;
    send_msg(stream, b'c', &[])?; // CopyDone
    send_command_complete(stream, &format!("COPY {}", rows.len()))
}
