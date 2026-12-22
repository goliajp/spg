//! A refused call found in the statement's text as the client wrote it:
//! the first call of the name that, read on its own and unfolded, the
//! caller would refuse the same way.

use alloc::vec::Vec;
use core::ops::Range;

use super::{Text, word as is_word};
use crate::ast::Expr;
use crate::lexer::{self, Token};

/// The 1-based position of the first call `word(…)` in `input`, not
/// written with a schema, whose text read as one expression `judged`
/// accepts.
#[must_use]
pub fn call_position(
    input: &str,
    dialect: lexer::Dialect,
    word: &str,
    judged: &dyn Fn(&Expr) -> bool,
) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    let all = 0..text.tokens.len();
    text.position(text.call_in(all, word, judged)?)
}

/// The 1-based position of the first call `word(…)` in statement
/// `statement` of the body `input` gives its routine, not written with a
/// schema, whose text read as one expression `judged` accepts.
#[must_use]
pub fn body_call_position(
    input: &str,
    dialect: lexer::Dialect,
    word: &str,
    statement: usize,
    judged: &dyn Fn(&Expr) -> bool,
) -> Option<usize> {
    let text = Text::of(input, dialect)?;
    let within = text.body_statement(statement)?;
    text.position(text.call_in(within, word, judged)?)
}

impl Text<'_> {
    /// The token `CREATE [OR REPLACE] {FUNCTION | PROCEDURE}` names its
    /// routine by, past any schema.
    pub(super) fn declared_routine(&self) -> Option<usize> {
        let t = &self.tokens;
        let kind = match t.as_slice() {
            [Token::Create, Token::Or, r, ..] if is_word(r, "replace") => 3,
            [Token::Create, ..] => 1,
            _ => return None,
        };
        let routine = |t: &Token| is_word(t, "function") || is_word(t, "procedure");
        t.get(kind).filter(|t| routine(t))?;
        (kind + 1..t.len())
            .step_by(2)
            .find(|&i| !matches!(t.get(i + 1), Some(Token::Dot)))
    }

    /// The tokens of statement `k` of the `RETURN` or `BEGIN ATOMIC` body
    /// the statement gives its routine; an empty statement is none.
    pub(super) fn body_statement(&self, k: usize) -> Option<Range<usize>> {
        let t = &self.tokens;
        let top = |i: usize| self.depth[i] == 0;
        let atomic = |i: usize| t.get(i + 1).is_some_and(|n| is_word(n, "atomic"));
        let open = (self.declared_routine()? + 1..t.len()).find(|&i| {
            top(i) && (is_word(&t[i], "return") || (matches!(t[i], Token::Begin) && atomic(i)))
        })?;
        if !matches!(t[open], Token::Begin) {
            return (k == 0).then_some(open + 1..t.len());
        }
        let first = open + 2;
        let (mut from, mut seen) = (first, 0);
        for i in first..=t.len() {
            if i < t.len() && !(top(i) && matches!(t[i], Token::Semicolon)) {
                continue;
            }
            if t[from..i].iter().any(|x| !matches!(x, Token::Eof)) {
                if seen == k {
                    return Some(from..i);
                }
                seen += 1;
            }
            from = i + 1;
        }
        None
    }

    fn call_in(
        &self,
        mut within: Range<usize>,
        word: &str,
        judged: &dyn Fn(&Expr) -> bool,
    ) -> Option<usize> {
        let tokens = &self.tokens;
        within.find(|&i| {
            if !self.spelt(i, word)
                || (i > 0 && matches!(tokens[i - 1], Token::Dot))
                || !matches!(tokens.get(i + 1), Some(Token::LParen))
            {
                return false;
            }
            let open = i + 1;
            let Some(close) = (open + 1..tokens.len())
                .find(|&k| self.depth[k] == self.depth[open] && matches!(tokens[k], Token::RParen))
            else {
                return false;
            };
            let mut span: Vec<Token> = tokens[i..=close].to_vec();
            span.push(Token::Eof);
            crate::parser::statement_text::written_expression(span).is_some_and(|e| judged(&e))
        })
    }
}

#[cfg(test)]
mod tests;
