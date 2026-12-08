//! A column an `ON CONFLICT (…)` target names bare is reported at the
//! target's opening parenthesis; one inside an expression element keeps
//! its own position (matches PG18 behavior).

use spg_engine::EngineError;
use spg_sql::lexer::{self, Dialect, Token};

/// The position of the target's `(` when `at` (1-based) is a bare column
/// element of an `ON CONFLICT` target the error says does not exist,
/// else `at`.
pub(in crate::pgwire) fn widen(e: &EngineError, sql: &str, at: usize) -> usize {
    let (_, msg) = super::super::engine_error_to_wire(e);
    let missing = crate::strip_internal_error_prefixes(&msg)
        .strip_prefix("column \"")
        .is_some_and(|r| r.ends_with("\" does not exist"));
    missing
        .then(|| target_paren(sql, at))
        .flatten()
        .unwrap_or(at)
}

fn target_paren(sql: &str, at: usize) -> Option<usize> {
    let (tokens, offsets) = lexer::tokenize_with_offsets(sql, Dialect::PG).ok()?;
    let chars = |i: usize| sql[..offsets[i]].chars().count() + 1;
    let i = (0..tokens.len()).find(|&i| chars(i) == at)?;
    let open = (2..i).rev().find(|&k| {
        tokens[k] == Token::LParen
            && tokens[k - 2] == Token::On
            && matches!(&tokens[k - 1], Token::Ident(w) if w.eq_ignore_ascii_case("conflict"))
    })?;
    // token i must stand directly in the target's parentheses, as a whole element
    let mut depth = 0usize;
    for t in &tokens[open + 1..i] {
        match t {
            Token::LParen => depth += 1,
            Token::RParen => depth = depth.checked_sub(1)?,
            _ => {}
        }
    }
    let starts = matches!(tokens[i - 1], Token::LParen | Token::Comma);
    let ends = matches!(
        tokens.get(i + 1),
        Some(Token::Comma | Token::RParen | Token::Ident(_))
    );
    let column = matches!(tokens[i], Token::Ident(_) | Token::QuotedIdent(_));
    (depth == 0 && starts && ends && column).then(|| chars(open))
}
