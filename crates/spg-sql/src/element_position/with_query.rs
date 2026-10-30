//! Where PostgreSQL points a data-modifying WITH query refused for where it
//! stands: at its name.

use super::Text;
use crate::lexer::{self, Token};

/// The 1-based position of the name of the first WITH query whose body is
/// an INSERT, UPDATE, DELETE or MERGE.
#[must_use]
pub fn modifying_with_position(input: &str, dialect: lexer::Dialect) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    let toks = &text.tokens;
    let dml = |t: &Token| {
        matches!(t, Token::Insert)
            || matches!(t, Token::Ident(w) if matches!(w.as_str(), "update" | "delete" | "merge"))
    };
    let at = (1..toks.len().saturating_sub(2)).find(|&i| {
        matches!(toks[i], Token::As) && matches!(toks[i + 1], Token::LParen) && dml(&toks[i + 2])
    })?;
    // past a column list, `w(a) AS (…)`
    let mut name = at - 1;
    if matches!(toks[name], Token::RParen) {
        name = (0..name)
            .rev()
            .find(|&k| matches!(toks[k], Token::LParen) && text.depth[k] == text.depth[name])?;
        name = name.checked_sub(1)?;
    }
    text.position(name)
}
