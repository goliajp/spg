//! `OPERATOR([schema.]op)`, at whose OPERATOR keyword PostgreSQL 18.6 puts the
//! caret of an error about the operator or the schema it names.

use super::Text;
use crate::lexer::{self, Token};

/// The index of the OPERATOR keyword whose parentheses hold token `i`.
pub(super) fn keyword_of(text: &Text<'_>, i: usize) -> Option<usize> {
    let word =
        |j: usize| matches!(&text.tokens[j], Token::Ident(w) if w.eq_ignore_ascii_case("operator"));
    let at = |j: usize, t: &Token| text.tokens.get(j) == Some(t);
    if i >= 2 && at(i - 1, &Token::LParen) && word(i - 2) {
        return Some(i - 2);
    }
    let schema = i >= 4 && at(i - 1, &Token::Dot) && at(i - 3, &Token::LParen);
    (schema && word(i - 4)).then(|| i - 4)
}

/// The OPERATOR keyword of the first `OPERATOR(schema.…)` naming `schema`.
#[must_use]
pub fn operator_schema_position(
    input: &str,
    dialect: lexer::Dialect,
    schema: &str,
) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    let i = (0..text.tokens.len()).find_map(|i| {
        let named =
            matches!(&text.tokens[i], Token::Ident(s) | Token::QuotedIdent(s) if s == schema);
        named.then(|| keyword_of(&text, i + 2)).flatten()
    })?;
    text.position(i)
}
