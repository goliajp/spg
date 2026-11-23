//! Where PostgreSQL points a set operation whose branches differ in their
//! number of columns: the first item of the first branch whose count
//! differs from the first branch's.

use alloc::vec::Vec;

use super::{Text, word};
use crate::lexer::{self, Token};

/// Whether token `i` begins a branch of a set operation: a SELECT after
/// UNION, INTERSECT or EXCEPT (and ALL or DISTINCT), parentheses between.
fn after_set_op(toks: &[Token], i: usize) -> bool {
    let mut k = i;
    while k > 0 && matches!(toks[k - 1], Token::LParen) {
        k -= 1;
    }
    while k > 0 && matches!(toks[k - 1], Token::All | Token::Distinct) {
        k -= 1;
    }
    k > 0
        && (matches!(toks[k - 1], Token::Union | Token::Except) || word(&toks[k - 1], "intersect"))
}

/// The first item of the SELECT at token `select`, and how many items its
/// list has.
fn select_list(text: &Text<'_>, select: usize) -> (usize, usize) {
    let toks = &text.tokens;
    let level = text.depth[select];
    let mut first = select + 1;
    while matches!(toks.get(first), Some(Token::All | Token::Distinct)) {
        first += 1;
    }
    let mut count = 1;
    for i in first..toks.len() {
        if text.depth[i] < level {
            break;
        }
        if text.depth[i] > level {
            continue;
        }
        match &toks[i] {
            Token::Comma => count += 1,
            Token::From
            | Token::Where
            | Token::Group
            | Token::Having
            | Token::Order
            | Token::Limit
            | Token::Offset
            | Token::For
            | Token::Union
            | Token::Except
            | Token::Semicolon
            | Token::RParen => break,
            t if word(t, "intersect") || word(t, "window") => break,
            _ => {}
        }
    }
    (first, count)
}

/// The 1-based position of the first item of the first branch of the
/// statement's set operation with a column count of its own.
#[must_use]
pub fn set_operation_position(input: &str, dialect: lexer::Dialect) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    let toks = &text.tokens;
    let selects: Vec<usize> = (0..toks.len())
        .filter(|&i| matches!(toks[i], Token::Select))
        .collect();
    let (_, want) = select_list(&text, *selects.first()?);
    let branch = selects
        .iter()
        .skip(1)
        .filter(|&&i| after_set_op(toks, i))
        .map(|&i| select_list(&text, i))
        .find(|&(_, n)| n != want)?;
    text.position(branch.0)
}
