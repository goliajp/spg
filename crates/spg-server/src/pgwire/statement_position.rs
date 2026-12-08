//! A prepared statement's text and where in it an error is: PostgreSQL
//! counts a position from the first character of the Parse message's
//! text, leading white space included, in whichever of Parse, Bind or
//! Execute raised it (18.6).

use std::borrow::Cow;
use std::collections::HashMap;

use spg_engine::EngineError;
use spg_sql::lexer::{Dialect, Token, tokenize_with_offsets};

use super::{Portal, PreparedStmt, engine_error_to_wire_conn, parse_error_position, read_cstring};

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

/// An Execute's ErrorResponse: SQLSTATE, message and position.
pub(super) type ExecuteError = (Cow<'static, str>, String, Option<usize>);

/// What Execute answers for `e` raised running `stmt`, or running
/// `rendered`, the text its AST gives once its parameters' values are
/// written in. A position is located in the client's text, which only
/// holds where the two read token for token alike, a parameter's value
/// being one token, or where both texts place it after the same prefix.
pub(super) fn refusal(
    e: &EngineError,
    conn_state: &crate::ConnState,
    stmt: &PreparedStmt,
    rendered: Option<&str>,
) -> ExecuteError {
    let (code, msg) = engine_error_to_wire_conn(e, conn_state);
    let at = parse_error_position(e, &stmt.sql).filter(|&at| {
        rendered.is_none_or(|r| {
            let prefix = |s: &str| s.chars().take(at - 1).collect::<String>();
            same_tokens(&stmt.sql, r)
                || (parse_error_position(e, r) == Some(at) && prefix(&stmt.sql) == prefix(r))
        })
    });
    let lead = stmt.text.chars().take_while(|c| c.is_whitespace()).count();
    (code, msg, at.map(|at| at + lead))
}

fn same_tokens(sql: &str, rendered: &str) -> bool {
    let tokenize = |s| tokenize_with_offsets(s, Dialect::PG).map(|(t, _)| t);
    let (Ok(written), Ok(run)) = (tokenize(sql), tokenize(rendered)) else {
        return false;
    };
    written.len() == run.len()
        && written
            .iter()
            .zip(&run)
            .all(|(w, r)| matches!(w, Token::Placeholder(_)) || w == r)
}
