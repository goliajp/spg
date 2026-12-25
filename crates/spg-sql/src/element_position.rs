//! Where in a statement's text one of the values it writes starts, for
//! the Position PostgreSQL gives an error about that value: a cell of the
//! VALUES list, an item of the SELECT an INSERT reads, or the value a SET
//! assigns to a column. The engine names the element; the text is only
//! at hand on the error path, so it is found here by its place among the
//! tokens. A literal that names an object is found the same way.

use alloc::string::String;
use alloc::vec::Vec;

use crate::lexer::{self, Token};

mod call;
mod enclosing;
mod explicit_operator;
mod inside_parens;
mod operator_before;
mod repeated_key;
mod set_ops;
mod ungrouped;
mod with_query;
pub use call::{body_call_position, call_position};
pub use enclosing::{call_position_from, enclosing_call_position, in_position};
pub use explicit_operator::operator_schema_position;
pub use operator_before::{catalog_operator_at, operator_position};
pub use repeated_key::repeated_key_position;
pub use set_ops::set_operation_position;
pub use ungrouped::ungrouped_column_position;
pub use with_query::{NESTED_WRITE, modifying_with_position, modifying_with_verb};

/// One value a statement writes, by its place in the statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Element {
    /// Cell `col` of row `row` of the first VALUES list.
    Value { row: usize, col: usize },
    /// Item `k` of the first SELECT list outside any parentheses.
    Item(usize),
    /// The value a SET assigns to the column.
    Set(String),
    /// The condition of the statement's own last WHERE.
    Where,
    /// Field `k` of the row constructor that element `of` is, or of the
    /// values a MERGE's `INSERT` names; `of` is filled in by whoever knows
    /// where the row stands.
    Field {
        of: Option<alloc::boxed::Box<Element>>,
        k: usize,
    },
    /// The `nth` token from token `from` on spelt `word`, ignoring case:
    /// a node inside an expression, by the first word of it.
    Word {
        from: usize,
        word: String,
        nth: usize,
    },
    /// The last operator spelt `op` before token `before`.
    OperatorBefore { before: usize, op: String },
    /// A comparison immediately after the column name at `from`.
    ComparisonAfterName { from: usize, op: &'static str },
    /// A refused call of `word`, the `nth` call of that name in the part of
    /// the statement the engine checked; the server finds the call in the
    /// text, and only falls back on `nth` when it does not.
    Call { word: String, nth: usize },
    /// A refused call of `word` in statement `statement` of the `RETURN` or
    /// `BEGIN ATOMIC` body the statement gives a routine. The server reads
    /// that statement's calls as the body reads them: `hidden` are the
    /// parameters a column hides, or may hide, somewhere in it, `qualified`
    /// whether the routine's name qualifies a parameter there. `nth` is as
    /// in `Call`, counted among that statement's tokens.
    BodyCall {
        word: String,
        nth: usize,
        statement: usize,
        hidden: Vec<String>,
        qualified: bool,
    },
}

fn word(t: &Token, w: &str) -> bool {
    matches!(t, Token::Ident(s) if s.eq_ignore_ascii_case(w))
}

/// A statement's tokens, where each starts, and the nesting each stands at.
struct Text<'a> {
    input: &'a str,
    tokens: Vec<Token>,
    offsets: Vec<usize>,
    depth: Vec<usize>,
}

impl<'a> Text<'a> {
    fn of(input: &'a str, dialect: lexer::Dialect) -> Option<Self> {
        let (tokens, offsets) = lexer::tokenize_with_offsets(input, dialect).ok()?;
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
        Some(Self {
            input,
            tokens,
            offsets,
            depth,
        })
    }

    /// The 1-based character position token `i` starts at.
    fn position(&self, i: usize) -> Option<usize> {
        let byte_off = *self.offsets.get(i)?;
        if byte_off > self.input.len() || !self.input.is_char_boundary(byte_off) {
            return None;
        }
        Some(self.input[..byte_off].chars().count() + 1)
    }

    /// Whether token `i`, as written, is spelt `word`, ignoring case and quotes.
    fn spelt(&self, i: usize, word: &str) -> bool {
        let end = self.offsets.get(i + 1).copied().unwrap_or(self.input.len());
        let text = self
            .input
            .get(self.offsets[i]..end)
            .unwrap_or("")
            .trim_end();
        text.trim_matches('"').eq_ignore_ascii_case(word)
    }

    /// The start of element `n` of a comma list opening at `from`, at `at`.
    fn nth(&self, from: usize, at: usize, n: usize) -> Option<usize> {
        let mut seen = 0;
        let mut start = from;
        for i in from..self.tokens.len() {
            if self.depth[i] < at {
                return None;
            }
            if self.depth[i] == at && matches!(self.tokens[i], Token::Comma) {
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
    }

    /// Field `k` of the row constructor, `ROW(…)` or `(…)`, at token `at`.
    fn field(&self, at: usize, k: usize) -> Option<usize> {
        // a row stands past `ROW`, a MERGE's inserted values past `INSERT VALUES`
        let past = |t: &Token| word(t, "row") || matches!(t, Token::Insert | Token::Values);
        let open = (at..self.tokens.len()).find(|&i| !past(&self.tokens[i]))?;
        if !matches!(self.tokens.get(open), Some(Token::LParen)) {
            return None;
        }
        self.nth(open + 1, self.depth[open] + 1, k)
    }

    /// The token element `el` starts at.
    fn element(&self, el: &Element) -> Option<usize> {
        let (tokens, depth) = (&self.tokens, &self.depth);
        match el {
            Element::Field { of, k } => self.field(self.element(of.as_deref()?)?, *k),
            Element::ComparisonAfterName { from, op } => {
                operator_before::comparison_after_name(self, *from, op)
            }
            Element::OperatorBefore { before, op } => operator_before::index(self, *before, op),
            Element::Word { from, word, nth } => (*from..tokens.len())
                .filter(|&i| self.spelt(i, word))
                .nth(*nth),
            Element::Call { word, nth } if *nth > 0 => {
                (0..tokens.len()).filter(|&i| self.spelt(i, word)).nth(*nth)
            }
            Element::Call { .. } => None,
            Element::BodyCall {
                word,
                nth,
                statement,
                ..
            } if *nth > 0 => self
                .body_statement(*statement)?
                .filter(|&i| self.spelt(i, word))
                .nth(*nth),
            Element::BodyCall { .. } => None,
            Element::Value { row, col } => {
                let v = tokens.iter().position(|t| matches!(t, Token::Values))?;
                let rows: Vec<usize> = (v + 1..tokens.len())
                    .filter(|&i| depth[i] == depth[v] && matches!(tokens[i], Token::LParen))
                    .collect();
                let open = *rows.get(*row)?;
                self.nth(open + 1, depth[v] + 1, *col)
            }
            Element::Where => {
                let own = |i: &usize| depth[*i] == 0 && matches!(tokens[*i], Token::Where);
                Some((0..tokens.len()).rev().find(own)? + 1)
            }
            Element::Item(k) => {
                let s = (0..tokens.len())
                    .find(|&i| depth[i] == 0 && matches!(tokens[i], Token::Select))?;
                self.nth(s + 1, 0, *k)
            }
            Element::Set(col) => {
                let set = tokens.iter().position(|t| word(t, "set"))?;
                let names =
                    |t: &Token| matches!(t, Token::Ident(s) | Token::QuotedIdent(s) if s == col);
                let single = (set + 1..tokens.len().saturating_sub(2))
                    .find(|&i| names(&tokens[i]) && matches!(tokens[i + 1], Token::Eq));
                match single {
                    Some(i) => Some(i + 2),
                    // `SET (a, b) = (x, y)`
                    None => {
                        let open = set + 1;
                        let at = depth[open] + 1;
                        let close = (open + 1..tokens.len()).find(|&i| {
                            depth[i] == depth[open] && matches!(tokens[i], Token::RParen)
                        })?;
                        let j = (open + 1..close)
                            .filter(|&i| depth[i] == at && !matches!(tokens[i], Token::Comma))
                            .position(|i| names(&tokens[i]))?;
                        // past `=`, and `ROW`
                        let row = tokens.get(close + 2).is_some_and(|t| word(t, "row"));
                        self.nth(close + 3 + usize::from(row), at, j)
                    }
                }
            }
        }
    }
}

/// The 1-based character position where `el` starts in `input`.
#[must_use]
pub fn element_position(input: &str, dialect: lexer::Dialect, el: &Element) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    text.position(text.inside_parens(text.element(el)?))
}

/// The 1-based position of the first literal naming an object in `schema` (`'s.q'`).
#[must_use]
pub fn literal_naming(input: &str, dialect: lexer::Dialect, schema: &str) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    let prefix = alloc::format!("{schema}.");
    let i = text
        .tokens
        .iter()
        .position(|t| matches!(t, Token::String(s) if s.starts_with(&prefix)))?;
    text.position(i)
}

/// The 1-based position of the first `::` that casts to `type_name`.
#[must_use]
pub fn cast_position(input: &str, dialect: lexer::Dialect, type_name: &str) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    // the target as written, or with `pg_catalog.` before it
    let cast = (0..text.tokens.len()).find(|&i| match &text.tokens[i..] {
        [
            Token::DoubleColon,
            Token::Ident(s),
            Token::Dot,
            Token::Ident(t),
            ..,
        ] if s.eq_ignore_ascii_case("pg_catalog") => t.eq_ignore_ascii_case(type_name),
        [Token::DoubleColon, Token::Ident(t), ..] => t.eq_ignore_ascii_case(type_name),
        _ => false,
    })?;
    text.position(cast)
}

/// The 1-based position of the first `CAST (`.
#[must_use]
pub fn cast_call_position(input: &str, dialect: lexer::Dialect) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    let i = text
        .tokens
        .windows(2)
        .position(|w| word(&w[0], "cast") && matches!(w[1], Token::LParen))?;
    text.position(i)
}

/// The 1-based position of the first word `w`, any case, outside quotes.
#[must_use]
pub fn word_position(input: &str, dialect: lexer::Dialect, w: &str) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    let i = (0..text.tokens.len()).find(|&i| {
        !matches!(text.tokens[i], Token::String(_) | Token::QuotedIdent(_))
            && text
                .offsets
                .get(i)
                .and_then(|&o| input.get(o..o + w.len()))
                .is_some_and(|s| s.eq_ignore_ascii_case(w))
    })?;
    text.position(i)
}

/// The 1-based position of the first `COLLATE` that names `name`, written
/// bare or schema-qualified (`public.x`), outside quotes.
#[must_use]
pub fn collate_naming(input: &str, dialect: lexer::Dialect, name: &str) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    fn part(t: &Token) -> Option<&str> {
        match t {
            Token::Ident(s) | Token::QuotedIdent(s) => Some(s.as_str()),
            _ => None,
        }
    }
    let names = |rest: &[Token]| match rest {
        [a, Token::Dot, b, ..] => part(a).zip(part(b)).is_some_and(|(a, b)| {
            alloc::format!("{a}.{b}").eq_ignore_ascii_case(name) || b.eq_ignore_ascii_case(name)
        }),
        [a, ..] => part(a).is_some_and(|a| a.eq_ignore_ascii_case(name)),
        [] => false,
    };
    let i = (0..text.tokens.len())
        .find(|&i| word(&text.tokens[i], "collate") && names(&text.tokens[i + 1..]))?;
    text.position(i)
}

/// The 1-based position of the first `(` that opens a subquery, in PG text.
#[must_use]
pub fn subquery_position(input: &str) -> Option<usize> {
    let text = Text::of(input, lexer::Dialect::PG)?;
    let toks = &text.tokens;
    let i = (1..toks.len())
        .find(|&i| matches!((&toks[i - 1], &toks[i]), (Token::LParen, Token::Select)))?;
    text.position(i - 1)
}

/// The 1-based position of the first call `name(` `is_name` takes, after `GROUP` first.
#[must_use]
pub fn call_position_preferring_group_by(
    input: &str,
    dialect: lexer::Dialect,
    is_name: impl Fn(&str) -> bool,
) -> Option<usize> {
    call_position_after(input, dialect, |t| matches!(t, Token::Group), is_name)
}

/// The first call `is_name` accepts after the first token `after` accepts,
/// else the first anywhere.
pub fn call_position_after(
    input: &str,
    dialect: lexer::Dialect,
    after: impl Fn(&Token) -> bool,
    is_name: impl Fn(&str) -> bool,
) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    let call = |i: usize| {
        matches!(&text.tokens[i], Token::Ident(n) if is_name(n))
            && matches!(text.tokens.get(i + 1), Some(Token::LParen))
    };
    let start = text.tokens.iter().position(after);
    let i = start
        .and_then(|g| (g..text.tokens.len()).find(|&i| call(i)))
        .or_else(|| (0..text.tokens.len()).find(|&i| call(i)))?;
    text.position(i)
}
