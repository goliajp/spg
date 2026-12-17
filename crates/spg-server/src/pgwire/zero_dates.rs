//! A MySQL all-zero date met while a row is written: the statement's
//! error, carried through the encoders' `io::Error`.

use std::sync::Arc;

use spg_engine::EngineError;
use spg_storage::{ColumnSchema, Row, Value};

use super::statement_position::ExecuteError;
use super::{
    encode_data_row, engine_error_context, engine_error_to_wire_conn, parse_error_position,
    send_error_full,
};
use crate::{ConnState, ServerState};

#[derive(Debug)]
struct Refused(EngineError);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for Refused {}

/// Refuse a cell that is or holds an all-zero date.
pub(super) fn check(v: &Value<'_>, col: Option<&ColumnSchema>) -> std::io::Result<()> {
    spg_engine::zero_refusal::check_cell(v, col).map_err(|e| std::io::Error::other(Refused(e)))
}

/// What a failure to write a row is to the statement that sent it.
pub(super) fn row_error(e: std::io::Error) -> EngineError {
    match e.downcast::<Refused>() {
        Ok(Refused(refused)) => refused,
        Err(e) => EngineError::Unsupported(e.to_string()),
    }
}

/// Write `rows` to `wbuf`, or none of them and why not.
pub(super) fn encode_rows(
    wbuf: &mut Vec<u8>,
    columns: &[ColumnSchema],
    rows: &[Row<'static>],
    state: &ServerState,
) -> Result<(), EngineError> {
    let arena = bumpalo::Bump::new();
    let (style, tz) = crate::handles::local(state)
        .map(|e| (e.render_style(), e.session_tz()))
        .unwrap_or((Default::default(), spg_engine::SessionTz::Utc));
    let start = wbuf.len();
    for (i, row) in rows.iter().enumerate() {
        if let Err(e) = encode_data_row(wbuf, columns, row, &arena, &style, &tz) {
            wbuf.truncate(start);
            return Err(row_error(e));
        }
        if i == 0 {
            // room for the rest, so that the buffer grows once
            let first = wbuf.len() - start;
            wbuf.reserve(first.saturating_mul(rows.len() - 1).saturating_add(32));
        }
    }
    Ok(())
}

/// The ErrorResponse of `sql`, whose rows [`encode_rows`] did not write.
pub(super) fn send_refusal(
    wbuf: &mut Vec<u8>,
    e: &EngineError,
    sql: &str,
    state: &ServerState,
    conn: &ConnState,
) -> std::io::Result<()> {
    let (code, msg) = engine_error_to_wire_conn(e, conn);
    let context = engine_error_context(state);
    let at = parse_error_position(e, sql);
    send_error_full(wbuf, &code, &msg, at, context.as_deref())
}

/// What an Execute that resumes a portal answers for `e`.
pub(super) fn resumed(e: &EngineError, conn: &Arc<ConnState>) -> ExecuteError {
    let (code, msg) = engine_error_to_wire_conn(e, conn);
    (code, msg, None)
}
