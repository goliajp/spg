//! Where PostgreSQL points a data-modifying WITH query refused for where it
//! stands: at its name.

use super::{Text, word};
use crate::lexer::{self, Token};

/// PostgreSQL's refusal of a WITH query that changes rows and is not in the
/// statement's own WITH list.
pub const NESTED_WRITE: &str =
    "WITH clause containing a data-modifying statement must be at the top level";

/// The 1-based position of the name of the first WITH query [`NESTED_WRITE`]
/// refuses; none in a policy, whose expression PostgreSQL analyses apart
/// from the text.
#[must_use]
pub fn modifying_with_position(input: &str, dialect: lexer::Dialect) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    if text.tokens.get(1).is_some_and(|t| word(t, "policy")) {
        return None;
    }
    text.position(nested_write(&text)?.0)
}

/// The token of the INSERT, UPDATE, DELETE or MERGE that query's body is.
#[must_use]
pub fn modifying_with_verb(input: &str, dialect: lexer::Dialect) -> Option<usize> {
    nested_write(&Text::of(input, dialect)?).map(|(_, verb)| verb)
}

/// The name and the verb of the refused query whose body ends first: a body
/// is analysed whole before the query it belongs to is judged.
fn nested_write(text: &Text<'_>) -> Option<(usize, usize)> {
    (1..text.tokens.len())
        .filter(|&i| matches!(text.tokens[i], Token::LParen))
        .filter_map(|open| {
            let verb = change_in(text, open)?;
            let name = query_named(text, open)?;
            let inside = (open + 1..text.tokens.len())
                .take_while(|&i| text.depth[i] > text.depth[open])
                .count();
            (!in_own_list(text, name)).then_some((open + inside, name, verb))
        })
        .min()
        .map(|(_, name, verb)| (name, verb))
}

/// The verb of the body opening at `open` when it changes rows, past a WITH
/// list of its own.
fn change_in(text: &Text<'_>, open: usize) -> Option<usize> {
    let at = text.depth[open] + 1;
    let dml = |t: &Token| {
        matches!(t, Token::Insert) || ["update", "delete", "merge"].iter().any(|v| word(t, v))
    };
    let verb = (open + 1..text.tokens.len())
        .take_while(|&i| text.depth[i] >= at)
        .filter(|&i| text.depth[i] == at)
        .find(|&i| {
            let t = &text.tokens[i];
            dml(t) || matches!(t, Token::Select | Token::Values | Token::Table)
        })?;
    dml(&text.tokens[verb]).then_some(verb)
}

/// The name in `name [(columns)] AS [[NOT] MATERIALIZED] (`, `open` being
/// that last parenthesis.
fn query_named(text: &Text<'_>, open: usize) -> Option<usize> {
    let toks = &text.tokens;
    let mut i = open.checked_sub(1)?;
    if word(&toks[i], "materialized") {
        i = i.checked_sub(1)?;
        if matches!(toks[i], Token::Not) {
            i = i.checked_sub(1)?;
        }
    }
    if !matches!(toks[i], Token::As) {
        return None;
    }
    let name = i.checked_sub(1)?;
    if matches!(toks[name], Token::RParen) {
        return opening(text, name)?.checked_sub(1);
    }
    Some(name)
}

/// The parenthesis that `close` closes.
fn opening(text: &Text<'_>, close: usize) -> Option<usize> {
    (0..close)
        .rev()
        .find(|&k| matches!(text.tokens[k], Token::LParen) && text.depth[k] == text.depth[close])
}

/// Whether the WITH list that query `name` is in is the statement's own: it
/// starts the statement, or follows the words of a statement that holds one.
fn in_own_list(text: &Text<'_>, name: usize) -> bool {
    let (toks, at) = (&text.tokens, text.depth[name]);
    let with = (0..name)
        .rev()
        .take_while(|&k| text.depth[k] >= at)
        .find(|&k| text.depth[k] == at && word(&toks[k], "with"));
    let Some(with) = with else {
        return false;
    };
    let follows = |k: usize, words: &[&str]| {
        k.checked_sub(1)
            .is_some_and(|p| words.iter().any(|w| word(&toks[p], w)))
    };
    let Some(before) = with.checked_sub(1) else {
        return true;
    };
    match &toks[before] {
        Token::As | Token::For | Token::Semicolon => true,
        // `COPY (`, and a rule's several actions
        Token::LParen => follows(before, &["copy", "also", "instead", "do"]),
        Token::RParen => opening(text, before).is_some_and(|o| follows(o, &["explain"])),
        _ => follows(
            with,
            &[
                "explain", "analyze", "verbose", "also", "instead", "do", "atomic",
            ],
        ),
    }
}
