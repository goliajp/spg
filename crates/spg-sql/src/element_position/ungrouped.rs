//! Where PostgreSQL points a column the grouping does not cover: the first
//! reference to it that no aggregate encloses, looked for in the select
//! list, then ORDER BY, then HAVING, the order PostgreSQL checks them in.

use super::{Text, word};
use crate::lexer::{self, Token};

/// The 1-based position of the first reference to `name` (`t.v` or `v`)
/// outside any call `is_agg` accepts, in the main query's select list,
/// ORDER BY and HAVING, in that order. A window call's arguments are not
/// aggregated; FILTER and WITHIN GROUP belong to their aggregate.
#[must_use]
pub fn ungrouped_column_position(
    input: &str,
    dialect: lexer::Dialect,
    name: &str,
    is_agg: impl Fn(&str) -> bool,
) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    let toks = &text.tokens;
    let (qual, col) = name
        .split_once('.')
        .map_or((None, name), |(q, c)| (Some(q), c));
    // a whole row, `b.*`, is written as the bare name
    let (qual, col) = match (qual, col) {
        (Some(q), "*") => (None, q),
        other => other,
    };
    let select = (0..toks.len())
        .filter(|&i| matches!(toks[i], Token::Select))
        .min_by_key(|&i| text.depth[i])?;
    let top = text.depth[select];
    // the first reference in the select list, ORDER BY and HAVING
    let mut found: [Option<usize>; 3] = [None; 3];
    let mut clause = Some(0);
    let mut i = select + 1;
    while i < toks.len() {
        if let Some(next) = past_aggregate(&text, i, &is_agg) {
            i = next;
            continue;
        }
        if text.depth[i] == top {
            match &toks[i] {
                Token::From | Token::Where | Token::Group => clause = None,
                Token::Order => clause = Some(1),
                Token::Having => clause = Some(2),
                Token::Limit
                | Token::Offset
                | Token::For
                | Token::Union
                | Token::Except
                | Token::Semicolon => break,
                t if word(t, "window") || word(t, "intersect") => clause = None,
                _ => {}
            }
        }
        if let Some(c) = clause
            && found[c].is_none()
            && references(toks, i, qual, col)
        {
            found[c] = Some(i);
        }
        i += 1;
    }
    text.position(found.into_iter().flatten().next()?)
}

/// Past the aggregate call starting at `i`, with its WITHIN GROUP and
/// FILTER; `None` when `i` starts none, or a window call.
fn past_aggregate(text: &Text<'_>, i: usize, is_agg: &impl Fn(&str) -> bool) -> Option<usize> {
    let toks = &text.tokens;
    if !matches!(&toks[i], Token::Ident(n) if is_agg(n))
        || !matches!(toks.get(i + 1), Some(Token::LParen))
    {
        return None;
    }
    let close = |open: usize| {
        (open + 1..toks.len())
            .find(|&k| matches!(toks[k], Token::RParen) && text.depth[k] == text.depth[open])
    };
    let mut j = close(i + 1)? + 1;
    if toks.get(j).is_some_and(|t| word(t, "within"))
        && matches!(toks.get(j + 1), Some(Token::Group))
        && matches!(toks.get(j + 2), Some(Token::LParen))
    {
        j = close(j + 2)? + 1;
    }
    if toks.get(j).is_some_and(|t| word(t, "filter"))
        && matches!(toks.get(j + 1), Some(Token::LParen))
    {
        j = close(j + 1)? + 1;
    }
    if toks.get(j).is_some_and(|t| word(t, "over")) {
        return None;
    }
    Some(j)
}

/// Whether a column reference spelt `qual.col`, or a bare `col`, starts at `i`.
fn references(toks: &[Token], i: usize, qual: Option<&str>, col: &str) -> bool {
    let spells = |k: usize, s: &str| matches!(toks.get(k), Some(Token::Ident(n) | Token::QuotedIdent(n)) if n.eq_ignore_ascii_case(s));
    if i > 0 && matches!(toks[i - 1], Token::Dot) {
        return false;
    }
    if qual.is_some_and(|q| spells(i, q))
        && matches!(toks.get(i + 1), Some(Token::Dot))
        && spells(i + 2, col)
        && !matches!(toks.get(i + 3), Some(Token::Dot | Token::LParen))
    {
        return true;
    }
    spells(i, col) && !matches!(toks.get(i + 1), Some(Token::Dot | Token::LParen))
}
