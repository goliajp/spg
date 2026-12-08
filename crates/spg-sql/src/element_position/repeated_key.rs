//! Where PostgreSQL points a PRIMARY KEY or UNIQUE constraint whose column
//! list names a column twice: at the constraint, its `CONSTRAINT` keyword
//! when it is named.

use alloc::string::String;
use alloc::vec::Vec;

use super::{Text, word};
use crate::lexer::{self, Token};

/// The 1-based position of the first PRIMARY KEY or UNIQUE constraint in `input` whose column
/// list repeats a name, in CREATE TABLE or ALTER TABLE … ADD.
#[must_use]
pub fn repeated_key_position(input: &str, dialect: lexer::Dialect) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    let toks = &text.tokens;
    let at = (0..toks.len()).find(|&i| {
        let open = if word(&toks[i], "primary") && toks.get(i + 1).is_some_and(|t| word(t, "key")) {
            i + 2
        } else if word(&toks[i], "unique") {
            // `UNIQUE NULLS [NOT] DISTINCT (…)`
            (i + 1..toks.len().min(i + 5))
                .find(|&k| matches!(toks[k], Token::LParen | Token::Comma | Token::RParen))
                .unwrap_or(toks.len())
        } else {
            return false;
        };
        matches!(toks.get(open), Some(Token::LParen)) && repeats(&text, open)
    })?;
    let named = at >= 2 && word(&toks[at - 2], "constraint");
    text.position(if named { at - 2 } else { at })
}

/// Whether the parenthesised name list opening at `open` names a column twice; an unquoted
/// name folds its ASCII letters only, as PostgreSQL folds it.
fn repeats(text: &Text<'_>, open: usize) -> bool {
    let inner = text.depth[open] + 1;
    let mut names: Vec<String> = Vec::new();
    let mut first = true;
    for i in open + 1..text.tokens.len() {
        if text.depth[i] < inner {
            break;
        }
        if text.depth[i] != inner {
            continue;
        }
        match &text.tokens[i] {
            Token::Comma => first = true,
            t if first => {
                first = false;
                let name = match t {
                    Token::Ident(s) => s.to_ascii_lowercase(),
                    Token::QuotedIdent(s) => s.clone(),
                    _ => continue,
                };
                if names.contains(&name) {
                    return true;
                }
                names.push(name);
            }
            _ => {}
        }
    }
    false
}
