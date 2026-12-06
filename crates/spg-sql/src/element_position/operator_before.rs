//! The operator an error is about. PostgreSQL 18.6 puts the caret at the
//! operator it could not resolve: in `a || ':' || b` at the second `||`
//! when that one fails, so the first `||` in the text is not always it.

use super::{Text, explicit_operator};
use crate::lexer::{self, Token};

/// Whether token `i` is an operator spelt `op`.
fn spells(text: &Text<'_>, i: usize, op: &str) -> bool {
    let word = matches!(
        text.tokens[i],
        Token::String(_) | Token::Ident(_) | Token::QuotedIdent(_)
    );
    let at = text
        .offsets
        .get(i)
        .and_then(|&o| text.input.get(o..o + op.len()));
    !word && at == Some(op)
}

/// The 1-based position of the first operator token spelled `op`, at its
/// `OPERATOR` keyword when it is written `OPERATOR(op)`.
#[must_use]
pub fn operator_position(input: &str, dialect: lexer::Dialect, op: &str) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    let i = (0..text.tokens.len()).find(|&i| spells(&text, i, op))?;
    text.position(explicit_operator::keyword_of(&text, i).unwrap_or(i))
}

/// Whether the operator at its diagnostic position was written with
/// `OPERATOR(pg_catalog.op)`. Without a position the spelling must be unique.
#[must_use]
pub fn catalog_operator_at(input: &str, op: &str, position: Option<usize>) -> bool {
    let Some(text) = Text::of(input, lexer::Dialect::PG) else {
        return false;
    };
    let mut candidates = (0..text.tokens.len()).filter_map(|i| {
        if !spells(&text, i, op) {
            return None;
        }
        let keyword = explicit_operator::keyword_of(&text, i);
        let at = text.position(keyword.unwrap_or(i));
        if position.is_some() && position != at {
            return None;
        }
        Some(keyword.is_some_and(|k| {
            i == k + 4
                && matches!(&text.tokens[k + 2], Token::Ident(s) | Token::QuotedIdent(s) if s == "pg_catalog")
                && text.tokens.get(i + 1) == Some(&Token::RParen)
        }))
    });
    candidates.next() == Some(true) && candidates.next().is_none()
}

/// The token of the last `op` before token `before` (the first operand the
/// error's operator takes on its right).
pub(super) fn index(text: &Text<'_>, before: usize, op: &str) -> Option<usize> {
    let i = (0..before.min(text.tokens.len()))
        .rev()
        .find(|&i| spells(text, i, op))?;
    Some(explicit_operator::keyword_of(text, i).unwrap_or(i))
}

pub(super) fn comparison_after_name(text: &Text<'_>, from: usize, op: &str) -> Option<usize> {
    let mut next = from + 1;
    while text.tokens.get(next) == Some(&Token::Dot) {
        next += 2;
    }
    while text.tokens.get(next) == Some(&Token::RParen) {
        next += 1;
    }
    let expected = match op {
        "=" => Token::Eq,
        "<>" => Token::NotEq,
        "<" => Token::Lt,
        "<=" => Token::LtEq,
        ">" => Token::Gt,
        ">=" => Token::GtEq,
        _ => return None,
    };
    (text.tokens.get(next) == Some(&expected)).then_some(next)
}
