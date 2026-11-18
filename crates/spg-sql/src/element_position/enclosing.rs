//! Where the call around a token starts: PostgreSQL points an aggregate
//! refused for where it stands at the call, which the engine knows only by
//! a column it reads.

use super::Text;
use crate::lexer::{self, Token};

/// The 1-based position of the innermost call `is_name` accepts whose
/// parentheses enclose token `inner`.
#[must_use]
pub fn enclosing_call_position(
    input: &str,
    dialect: lexer::Dialect,
    inner: usize,
    is_name: impl Fn(&str) -> bool,
) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    let toks = &text.tokens;
    let encloses = |open: usize| {
        (open + 1..toks.len())
            .find(|&k| matches!(toks[k], Token::RParen) && text.depth[k] == text.depth[open])
            .is_some_and(|close| close > inner)
    };
    let call = (0..inner.min(toks.len()).saturating_sub(1))
        .rev()
        .find(|&i| {
            matches!(&toks[i], Token::Ident(n) if is_name(n))
                && matches!(toks[i + 1], Token::LParen)
                && encloses(i + 1)
        })?;
    text.position(call)
}

/// The first call `is_name` accepts at token `from` or after it.
pub fn call_position_from(
    input: &str,
    dialect: lexer::Dialect,
    from: usize,
    is_name: impl Fn(&str) -> bool,
) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    let toks = &text.tokens;
    let call = (from..toks.len().saturating_sub(1)).find(|&i| {
        matches!(&toks[i], Token::Ident(n) if is_name(n)) && matches!(toks[i + 1], Token::LParen)
    })?;
    text.position(call)
}

/// The first `IN`, or the `NOT` written before it.
pub fn in_position(input: &str, dialect: lexer::Dialect) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    let i = text.tokens.iter().position(|t| matches!(t, Token::In))?;
    let at = match i.checked_sub(1).map(|p| &text.tokens[p]) {
        Some(Token::Not) => i - 1,
        _ => i,
    };
    text.position(at)
}
