//! A prepared statement's text and where in it an error is: PostgreSQL
//! counts a position from the first character of the Parse message's
//! text, leading white space included, in whichever of Parse, Bind or
//! Execute raised it (18.6).

use std::borrow::Cow;
use std::collections::HashMap;

use spg_engine::{
    EngineError, mysql_located_text, mysql_logged_text, substitute_placeholders_typed,
};
use spg_sql::ast::Statement;
use spg_sql::lexer::{Dialect, Token, tokenize_with_offsets};
use spg_sql::parser::parse_statement;
use spg_storage::Value;

use super::{
    Portal, PreparedStmt, engine_error_to_wire_conn, missing, parse_error_position, read_cstring,
};

/// `ast`, a prepared statement, as SQL with `params` bound.
pub(super) fn bound_text(
    ast: Statement,
    params: &[Value<'static>],
    oids: &[u32],
) -> Result<String, EngineError> {
    bound(ast, params, oids, mysql_logged_text)
}

/// `ast` with `params` bound, written by `text`.
fn bound(
    mut ast: Statement,
    params: &[Value<'static>],
    oids: &[u32],
    text: fn(&Statement) -> String,
) -> Result<String, EngineError> {
    substitute_placeholders_typed(&mut ast, params, oids)?;
    Ok(text(&ast))
}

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

/// What Execute answers for `e` raised running `stmt` with `params`
/// bound. A position is located in the client's text; with parameters it
/// is sent only where the text the statement renders to once their values
/// are written in places it on the same token, not a parameter, and, for a
/// literal found by searching the text, where no parameter's value could be
/// the one refused: a bound value has no position.
pub(super) fn refusal(
    e: &EngineError,
    conn_state: &crate::ConnState,
    stmt: &PreparedStmt,
    params: &[Value<'static>],
) -> ExecuteError {
    let (code, msg) = engine_error_to_wire_conn(e, conn_state);
    let at = missing::located_position(e, &stmt.sql)
        .filter(|&at| params.is_empty() || in_both(e, stmt, params, at).is_some())
        .map(|at| super::position::widen(e, &stmt.sql, at));
    let lead = stmt.text.chars().take_while(|c| c.is_whitespace()).count();
    (code, msg, at.map(|at| at + lead))
}

fn in_both(
    e: &EngineError,
    stmt: &PreparedStmt,
    params: &[Value<'static>],
    at: usize,
) -> Option<()> {
    let render = |ast: Statement| bound(ast, params, &stmt.bind_oids, mysql_located_text).ok();
    let rendered = render(stmt.ast.clone())?;
    let there = missing::located_position(e, &rendered)?;
    let tokenize = |s: &str| tokenize_with_offsets(s, Dialect::PG).ok();
    let (written, written_at) = tokenize(&stmt.sql)?;
    let (run, run_at) = tokenize(&rendered)?;
    let here = token_at(&stmt.sql, &written_at, at)?;
    let there = token_at(&rendered, &run_at, there)?;
    // the rendering parenthesizes expressions: (- '10'), (t2.id + 0)
    let bare = |t: &&Token| !matches!(t, Token::LParen | Token::RParen);
    // each parameter's value as it renders alone: `-5`, `'…'::date`
    let mut values: Vec<Option<Vec<Token>>> = vec![None; params.len()];
    let mut value = |n: u16| -> Option<Vec<Token>> {
        let slot = values.get_mut(usize::from(n).checked_sub(1)?)?;
        if slot.is_none() {
            let one = render(parse_statement(&format!("SELECT ${n}")).ok()?)?;
            let tokens = tokenize(&one)?.0;
            // less `SELECT` and the end of input
            let alone = tokens.get(1..tokens.len().checked_sub(1)?)?;
            *slot = Some(alone.iter().filter(bare).cloned().collect());
        }
        slot.clone()
    };
    // up to the token, or from it to the end, the two texts read alike but
    // for each parameter's value (the rendering also adds what was left
    // out before or after it: `MERGE INTO t t USING t2 t2`)
    let run: Vec<(usize, &Token)> = run.iter().enumerate().filter(|(_, t)| bare(t)).collect();
    let token = &written[here.0];
    let mut lands = |written: &mut dyn Iterator<Item = &Token>,
                     run: &mut dyn Iterator<Item = &(usize, &Token)>| {
        for t in written.filter(bare) {
            if let Token::Placeholder(n) = t {
                for _ in 0..value(*n)?.len() {
                    run.next()?;
                }
            } else if !run.next().is_some_and(|r| alike(r.1, t)) {
                return None;
            }
        }
        let &(i, r) = run.next()?;
        (alike(r, token) && (i, here.1) == there).then_some(())
    };
    let found = lands(&mut written[..here.0].iter(), &mut run.iter()).is_some()
        || lands(
            &mut written[here.0 + 1..].iter().rev(),
            &mut run.iter().rev(),
        )
        .is_some();
    if !found || matches!(token, Token::Placeholder(_)) || !bare(&token) {
        return None;
    }
    // a literal the error's text was searched for, which a value could also be
    let carried = matches!(e, EngineError::Parse(_) | EngineError::Located { .. })
        || e.error_token().is_some();
    if carried || !matches!(written[here.0], Token::String(_)) {
        return Some(());
    }
    let placeholders: Vec<u16> = written
        .iter()
        .filter_map(|t| match t {
            Token::Placeholder(n) => Some(*n),
            _ => None,
        })
        .collect();
    for n in placeholders {
        for t in value(n)? {
            let Token::String(s) = t else { continue };
            let alone = format!("SELECT '{}'", s.replace('\'', "''"));
            if parse_error_position(e, &alone).is_some() {
                return None;
            }
        }
    }
    Some(())
}

/// The token of `sql` the 1-based character position `at` falls in, and
/// how many characters into it.
fn token_at(sql: &str, offsets: &[usize], at: usize) -> Option<(usize, usize)> {
    let byte = sql
        .char_indices()
        .nth(at.checked_sub(1)?)
        .map_or(sql.len(), |(b, _)| b);
    let i = offsets.partition_point(|&o| o <= byte).checked_sub(1)?;
    Some((i, sql[offsets[i]..byte].chars().count()))
}

/// The same token, a word the rendering spells in lower case included.
fn alike(run: &Token, written: &Token) -> bool {
    match (run, written) {
        (Token::Ident(r), Token::Ident(w)) => r.eq_ignore_ascii_case(w),
        _ => run == written,
    }
}
