//! Where in a statement's text one of the values it writes starts, for
//! the Position PostgreSQL gives an error about that value: a cell of the
//! VALUES list, an item of the SELECT an INSERT reads, or the value a SET
//! assigns to a column. The engine names the element; the text is only
//! at hand on the error path, so it is found here by its place among the
//! tokens. A literal that names an object is found the same way.

use alloc::string::String;
use alloc::vec::Vec;

use crate::lexer::{self, Token};

/// One value a statement writes, by its place in the statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Element {
    /// Cell `col` of row `row` of the first VALUES list.
    Value { row: usize, col: usize },
    /// Item `k` of the first SELECT list outside any parentheses.
    Item(usize),
    /// The value a SET assigns to the column.
    Set(String),
}

fn word(t: &Token, w: &str) -> bool {
    matches!(t, Token::Ident(s) if s.eq_ignore_ascii_case(w))
}

/// The 1-based character position where `el` starts in `input`.
#[must_use]
pub fn element_position(input: &str, dialect: lexer::Dialect, el: &Element) -> Option<usize> {
    let (tokens, offsets) = lexer::tokenize_with_offsets(input, dialect).ok()?;
    // the nesting each token stands at
    let mut depth = Vec::with_capacity(tokens.len());
    let mut d = 0usize;
    for t in &tokens {
        if matches!(t, Token::RParen | Token::RBracket) {
            d = d.saturating_sub(1);
        }
        depth.push(d);
        if matches!(t, Token::LParen | Token::LBracket) {
            d += 1;
        }
    }
    // the start of element `n` of a comma list opening at `from`, at `at`
    let nth = |from: usize, at: usize, n: usize| -> Option<usize> {
        let mut seen = 0;
        let mut start = from;
        for i in from..tokens.len() {
            if depth[i] < at {
                return None;
            }
            if depth[i] == at && matches!(tokens[i], Token::Comma) {
                if seen == n {
                    return None;
                }
                seen += 1;
                start = i + 1;
            }
            if seen == n && i == start {
                return Some(i);
            }
        }
        None
    };
    let i = match el {
        Element::Value { row, col } => {
            let v = tokens.iter().position(|t| matches!(t, Token::Values))?;
            let rows: Vec<usize> = (v + 1..tokens.len())
                .filter(|&i| depth[i] == depth[v] && matches!(tokens[i], Token::LParen))
                .collect();
            let open = *rows.get(*row)?;
            nth(open + 1, depth[v] + 1, *col)?
        }
        Element::Item(k) => {
            let s =
                (0..tokens.len()).find(|&i| depth[i] == 0 && matches!(tokens[i], Token::Select))?;
            nth(s + 1, 0, *k)?
        }
        Element::Set(col) => {
            let set = tokens.iter().position(|t| word(t, "set"))?;
            let names =
                |t: &Token| matches!(t, Token::Ident(s) | Token::QuotedIdent(s) if s == col);
            let single = (set + 1..tokens.len().saturating_sub(2))
                .find(|&i| names(&tokens[i]) && matches!(tokens[i + 1], Token::Eq));
            match single {
                Some(i) => i + 2,
                // `SET (a, b) = (x, y)`
                None => {
                    let open = set + 1;
                    let at = depth[open] + 1;
                    let close = (open + 1..tokens.len())
                        .find(|&i| depth[i] == depth[open] && matches!(tokens[i], Token::RParen))?;
                    let j = (open + 1..close)
                        .filter(|&i| depth[i] == at && !matches!(tokens[i], Token::Comma))
                        .position(|i| names(&tokens[i]))?;
                    nth(close + 3, at, j)?
                }
            }
        }
    };
    let byte_off = *offsets.get(i)?;
    if byte_off > input.len() || !input.is_char_boundary(byte_off) {
        return None;
    }
    Some(input[..byte_off].chars().count() + 1)
}

/// The 1-based character position of the first string literal that names
/// an object in `schema` (`'s.q'`), as `nextval('s.q')` does.
#[must_use]
pub fn literal_naming(input: &str, dialect: lexer::Dialect, schema: &str) -> Option<usize> {
    let (tokens, offsets) = lexer::tokenize_with_offsets(input, dialect).ok()?;
    let prefix = alloc::format!("{schema}.");
    let i = tokens
        .iter()
        .position(|t| matches!(t, Token::String(s) if s.starts_with(&prefix)))?;
    let byte_off = *offsets.get(i)?;
    if byte_off > input.len() || !input.is_char_boundary(byte_off) {
        return None;
    }
    Some(input[..byte_off].chars().count() + 1)
}
