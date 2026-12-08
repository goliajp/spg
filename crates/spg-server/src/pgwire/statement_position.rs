//! A prepared statement's text and where in it an error is: PostgreSQL
//! counts a position from the first character of the Parse message's
//! text, leading white space included, in whichever of Parse, Bind or
//! Execute raised it (18.6).

use std::collections::HashMap;

use spg_engine::EngineError;

use super::{Portal, PreparedStmt, parse_error_position, read_cstring};

/// What the client sent for the statement the Execute in `body` runs.
pub(super) fn executed_text<'a>(
    body: &[u8],
    portals: &HashMap<String, Portal>,
    prepared: &'a HashMap<String, PreparedStmt>,
) -> &'a str {
    let mut cur = 0;
    read_cstring(body, &mut cur)
        .and_then(|n| portals.get(n))
        .and_then(|p| prepared.get(&p.stmt_name))
        .map_or("", |s| s.text.as_str())
}

/// Where `e` is in `text`, the Parse text, of which `sql` is what was
/// parsed: `text` trimmed, less a trailing `;`.
pub(super) fn in_parse_text(e: &EngineError, text: &str, sql: &str) -> Option<usize> {
    let lead = text.chars().take_while(|c| c.is_whitespace()).count();
    parse_error_position(e, sql)?.checked_add(lead)
}
