//! A simple-query message as PostgreSQL reads it: every statement parsed
//! before any runs, each error placed in the whole message, and COPY where
//! it stands.

use std::cell::Cell;
use std::sync::Arc;

use super::{
    CopyIntent, CopyToSource, ReadWrite, engine_error_to_wire_conn, handle_copy_from_file,
    handle_copy_from_stdin, handle_copy_to_file, handle_copy_to_stdout, parse_error_position,
    send_error_pos, split_top_level_statements,
};
use crate::{Role, ServerState};

thread_local! {
    /// How many characters of the message precede the statement running.
    static BEFORE: Cell<usize> = const { Cell::new(0) };
}

/// Where in the message a place in the statement running is.
pub(super) fn in_message(position: usize) -> Option<usize> {
    position.checked_add(BEFORE.with(Cell::get))
}

/// `part` of `message` is what runs, less its leading white space.
pub(super) fn begin(message: &[u8], part: &[u8]) {
    let start = (part.as_ptr() as usize).saturating_sub(message.as_ptr() as usize);
    let blank = part.iter().take_while(|b| b.is_ascii_whitespace()).count();
    let before = message.get(..start + blank).unwrap_or_default();
    let chars = before.iter().filter(|b| (**b & 0xc0) != 0x80).count();
    BEFORE.with(|c| c.set(chars));
}

/// The message is answered.
pub(super) fn end() {
    BEFORE.with(|c| c.set(0));
}

/// The statements of `message`, without the ones that are only comments;
/// each with the `;` that ends it.
pub(super) fn statements(message: &[u8]) -> Vec<&[u8]> {
    let text = |s: &[u8]| {
        std::str::from_utf8(s).map(|t| !spg_sql::tx_control::statement_text(t).is_empty())
    };
    split_top_level_statements(message)
        .into_iter()
        .filter(|s| text(s).unwrap_or(true))
        .collect()
}

/// `part` of `message` and the `;` after it.
fn terminated<'m>(message: &'m [u8], part: &'m [u8]) -> &'m [u8] {
    let start = (part.as_ptr() as usize).saturating_sub(message.as_ptr() as usize);
    let end = start + part.len();
    message.get(start..=end).unwrap_or(part)
}

/// Send the first syntax error in `parts` of `message`; whether there was one.
pub(super) fn refuse_syntax(
    message: &[u8],
    parts: &[&[u8]],
    state: &Arc<ServerState>,
    conn_state: &crate::ConnState,
    wbuf: &mut Vec<u8>,
) -> std::io::Result<bool> {
    let Ok(engine) = crate::handles::local(state) else {
        return Ok(false);
    };
    for part in parts {
        let Ok(sql) = std::str::from_utf8(terminated(message, part)) else {
            continue;
        };
        let sql = sql.trim();
        if let Some(e) = engine.syntax_error_in(sql) {
            drop(engine);
            begin(message, part);
            let (code, msg) = engine_error_to_wire_conn(&e, conn_state);
            send_error_pos(wbuf, &code, &msg, parse_error_position(&e, sql))?;
            return Ok(true);
        }
    }
    Ok(false)
}

/// Run the COPY `sql` is, its own messages over `stream`.
pub(super) fn run_copy(
    stream: &mut dyn ReadWrite,
    state: &Arc<ServerState>,
    conn_state: &crate::ConnState,
    role: Role,
    tx_state: &mut u8,
    copy: CopyIntent,
    sql: &str,
) -> std::io::Result<()> {
    let (source, options) = match &copy {
        CopyIntent::From(spec) => {
            return handle_copy_from_stdin(stream, state, role, spec, tx_state, conn_state);
        }
        CopyIntent::FromFile(spec) => {
            return handle_copy_from_file(stream, state, role, spec, tx_state, conn_state);
        }
        CopyIntent::ToFile(spec) => {
            return handle_copy_to_file(stream, state, role, spec, conn_state.tx_id);
        }
        CopyIntent::To {
            table,
            table_qualified,
            columns,
            options,
        } => {
            let source = CopyToSource::Table {
                table,
                qualified: *table_qualified,
                columns: columns.as_deref(),
            };
            (source, options)
        }
        CopyIntent::ToQuery(query, options) => (CopyToSource::Query(query, sql), options),
    };
    let tx_id = conn_state.tx_id;
    handle_copy_to_stdout(stream, state, role, &source, options, tx_state, tx_id)
}
