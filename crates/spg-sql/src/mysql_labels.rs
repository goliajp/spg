//! The labels MySQL 9.7.2 gives a SELECT's columns where SPG's lexer has
//! folded an unquoted name to lower case: a column or an alias keeps its
//! case as written (`select userId as Uid` answers columns `Uid`), which a
//! client reading rows by name depends on. Read off the outermost SELECT
//! list's own tokens.

use alloc::string::String;
use alloc::vec::Vec;

use crate::lexer::{self, Dialect, Token};

/// The words that end a SELECT list at its own depth.
const ENDS: &[&str] = &[
    "from",
    "into",
    "where",
    "group",
    "having",
    "window",
    "order",
    "limit",
    "union",
    "except",
    "intersect",
    "for",
    "lock",
    ";",
];

/// The words MySQL lets stand between SELECT and the first item.
const MODIFIERS: &[&str] = &[
    "distinct",
    "all",
    "distinctrow",
    "high_priority",
    "straight_join",
    "sql_small_result",
    "sql_big_result",
    "sql_buffer_result",
    "sql_no_cache",
    "sql_calc_found_rows",
];

/// Per item of the outermost SELECT list of `sql`, the label as written of
/// an item that is a column or carries an alias, else `None`; `None` for the
/// whole list when it holds a `*`, or `sql` is not one SELECT.
#[must_use]
pub fn mysql_select_labels(sql: &str, dialect: Dialect) -> Option<Vec<Option<String>>> {
    let (tokens, offsets) = lexer::tokenize_with_offsets(sql, dialect).ok()?;
    let raw = |i: usize| raw_token(sql, &offsets, i);
    let items = select_items(&tokens, &raw)?;
    let mut labels = Vec::with_capacity(items.len());
    for it in &items {
        labels.push(match label(&tokens, it, &raw) {
            Item::Star => return None,
            Item::Label(l) => Some(l),
            Item::Expression => None,
        });
    }
    Some(labels)
}

/// Per item of the outermost SELECT list of `sql`, its first token past any
/// opening parentheses as written (comments are not tokens); `None` when
/// `sql` is not one SELECT.
#[must_use]
pub fn mysql_select_item_leads(sql: &str, dialect: Dialect) -> Option<Vec<&str>> {
    let (tokens, offsets) = lexer::tokenize_with_offsets(sql, dialect).ok()?;
    let raw = |i: usize| raw_token(sql, &offsets, i);
    let items = select_items(&tokens, &raw)?;
    let lead = |it: &Vec<usize>| {
        let i = it.iter().find(|&&i| !matches!(tokens[i], Token::LParen))?;
        Some(raw(*i))
    };
    items.iter().map(lead).collect()
}

/// Token `i` of `sql` as written, without the space after it.
fn raw_token<'a>(sql: &'a str, offsets: &[usize], i: usize) -> &'a str {
    let to = offsets.get(i + 1).copied().unwrap_or(sql.len());
    sql.get(offsets[i]..to).map_or("", str::trim_end)
}

/// The token indexes of each item of the outermost SELECT list.
fn select_items<'a>(tokens: &[Token], raw: &dyn Fn(usize) -> &'a str) -> Option<Vec<Vec<usize>>> {
    let word = |i: usize| raw(i).to_ascii_lowercase();
    // one statement only
    let more = tokens.windows(2).any(|w| {
        matches!(w[0], Token::Semicolon) && !matches!(w[1], Token::Semicolon | Token::Eof)
    });
    if more {
        return None;
    }
    let mut depth = 0usize;
    let mut start = None;
    for (i, t) in tokens.iter().enumerate() {
        match t {
            Token::LParen => depth += 1,
            Token::RParen => depth = depth.saturating_sub(1),
            Token::Select if depth == 0 => {
                start = Some(i + 1);
                break;
            }
            _ => {}
        }
    }
    let mut at = start?;
    while at < tokens.len() && MODIFIERS.contains(&word(at).as_str()) {
        at += 1;
    }
    let mut items: Vec<Vec<usize>> = alloc::vec![Vec::new()];
    let mut depth = 0usize;
    for i in at..tokens.len() {
        match &tokens[i] {
            Token::Eof => break,
            Token::LParen => depth += 1,
            Token::RParen => depth = depth.saturating_sub(1),
            Token::Comma if depth == 0 => {
                items.push(Vec::new());
                continue;
            }
            t if depth == 0
                && !matches!(t, Token::QuotedIdent(_) | Token::String(_))
                && ENDS.contains(&word(i).as_str()) =>
            {
                break;
            }
            _ => {}
        }
        items.last_mut()?.push(i);
    }
    Some(items)
}

/// What one SELECT item says about its label.
enum Item {
    Label(String),
    Expression,
    Star,
}

/// One item's label.
fn label<'a>(tokens: &[Token], it: &[usize], raw: &dyn Fn(usize) -> &'a str) -> Item {
    let kind = |k: usize| &tokens[it[k]];
    let n = it.len();
    if n == 0 || matches!(kind(n - 1), Token::Star) {
        return Item::Star;
    }
    let named = |k: usize| Item::Label(String::from(raw(it[k])));
    if !matches!(kind(n - 1), Token::Ident(_)) {
        return Item::Expression;
    }
    // a column, bare or qualified
    if (0..n).all(|k| {
        matches!(
            (k % 2, kind(k)),
            (0, Token::Ident(_) | Token::QuotedIdent(_)) | (1, Token::Dot)
        )
    }) {
        return named(n - 1);
    }
    let alias = n >= 2
        && matches!(
            kind(n - 2),
            Token::As
                | Token::Ident(_)
                | Token::QuotedIdent(_)
                | Token::RParen
                | Token::Integer(_)
                | Token::Float(_)
                | Token::Numeric(_)
                | Token::String(_)
        );
    if alias {
        return named(n - 1);
    }
    Item::Expression
}
