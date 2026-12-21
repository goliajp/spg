//! A type written with its modifier before a string: `time(3) '12:00'`,
//! `numeric(4,1) '12.34'`. It is the string cast to that type, as
//! PostgreSQL 18.6 reads it; without the string the words keep their other
//! reading, a function call.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::{Expr, Literal};
use crate::lexer::Token;

/// The type names spelled with keywords, whose modifier is one unsigned number.
fn takes_one_number(name: &Token) -> bool {
    match name {
        Token::Interval => true,
        Token::Ident(w) => ["time", "timestamp", "varchar", "char", "character", "nchar"]
            .iter()
            .any(|k| w.eq_ignore_ascii_case(k)),
        _ => false,
    }
}

fn is_word(token: Option<&Token>, words: &[&str]) -> bool {
    matches!(token, Some(Token::Ident(w)) if words.iter().any(|k| w.eq_ignore_ascii_case(k)))
}

/// Why the built-in type `name`, with `varying` after it, takes no such modifier.
fn modifier_refusal(name: &str, varying: bool, numbers: &[i64]) -> Option<String> {
    let length = match (name, varying) {
        ("varchar", _) | ("character", true) => "varchar",
        ("char" | "character" | "bpchar", _) => "char",
        ("varbit", _) | ("bit", true) => "varbit",
        ("bit", _) => "bit",
        _ => "",
    };
    let (kind, zone) = match name {
        "time" => ("TIME", ""),
        "timetz" => ("TIME", " WITH TIME ZONE"),
        "timestamp" => ("TIMESTAMP", ""),
        "timestamptz" => ("TIMESTAMP", " WITH TIME ZONE"),
        "numeric" | "decimal" | "dec" => {
            return (numbers.len() > 2).then(|| "invalid NUMERIC type modifier".into());
        }
        _ if length.is_empty() => return None,
        _ => ("", ""),
    };
    match *numbers {
        [n] if !length.is_empty() => {
            (n < 1).then(|| format!("length for type {length} must be at least 1"))
        }
        [n] => (n < 0).then(|| format!("{kind}({n}){zone} precision must not be negative")),
        _ => Some("invalid type modifier".into()),
    }
}

impl Parser {
    /// Whether the name just read starts a type with a modifier and a string after it.
    #[inline(never)]
    pub(super) fn modified_literal_ahead(&self, name: &Token) -> bool {
        if self.mysql_dialect {
            return false;
        }
        let at = |i: usize| self.tokens.get(i);
        let qualified = matches!(self.peek(), Token::Dot);
        let open = self.modifier_at(name);
        if !matches!(at(open), Some(Token::LParen)) {
            return false;
        }
        // `coalesce(1, 2) 'x'` is a call, then a string no type is before
        if !qualified && matches!(name, Token::Ident(w) if crate::keywords::names_no_type(w)) {
            return false;
        }
        let Some(mut next) = self.modifier_end(open, !qualified && takes_one_number(name)) else {
            return false;
        };
        if !qualified
            && is_word(Some(name), &["time", "timestamp"])
            && is_word(at(next), &["with", "without"])
            && is_word(at(next + 1), &["time"])
            && is_word(at(next + 2), &["zone"])
        {
            next += 3;
        }
        matches!(at(next), Some(Token::String(_)))
    }

    /// The literal [`Self::modified_literal_ahead`] saw, `name` its first word.
    #[inline(never)]
    pub(super) fn modified_literal(&mut self, name: Token) -> Result<Expr, ParseError> {
        let start = self.consumed_pos();
        let qualified = matches!(self.peek(), Token::Dot);
        self.pos = self.modifier_at(&name);
        if !qualified && takes_one_number(&name) {
            let number = matches!(self.tokens[self.pos + 1], Token::Integer(_));
            let end = self.pos + 1 + usize::from(number);
            if !number || !matches!(self.tokens[end], Token::RParen) {
                let message = format!("unexpected token {:?}", self.tokens[end]);
                return Err(self.err_at(end, message));
            }
        }
        let builtin = if qualified {
            is_word(Some(&name), &["pg_catalog"])
                || matches!(&name, Token::QuotedIdent(q) if q == "pg_catalog")
        } else {
            !matches!(&name, Token::Ident(w) if self.shadowing_schema_of(w, false).is_some())
                && !matches!(&name, Token::QuotedIdent(w) if self.shadowing_schema_of(w, true).is_some())
        };
        let word = if qualified {
            &self.tokens[self.pos - 1]
        } else {
            &name
        };
        let word = match word {
            Token::Ident(w) => Some(w.to_ascii_lowercase()),
            // in quotes these are no names of the grammar's types
            Token::QuotedIdent(q)
                if !matches!(q.as_str(), "char" | "character" | "decimal" | "dec") =>
            {
                Some(q.clone())
            }
            _ => None,
        };
        if builtin
            && let Some(word) = word
            && let Some((numbers, _)) = self.typmod_numbers(self.pos)
        {
            let varying = !qualified && self.pos > start + 1;
            if let Some(message) = modifier_refusal(&word, varying, &numbers) {
                return Err(self.err_at(start, message));
            }
        }
        // the cast's type reader starts at the name
        self.pos = start;
        self.tokens[start] = name;
        let target = self.parse_cast_target()?;
        if !matches!(self.peek(), Token::String(_)) {
            return Err(self.err(format!("unexpected token {:?}", self.peek())));
        }
        let Token::String(text) = self.advance() else {
            unreachable!("peeked a string");
        };
        Ok(Expr::Cast {
            expr: Box::new(Expr::Literal(Literal::String(text))),
            target,
        })
    }

    /// Where the `(` of a modifier stands after `name`, a schema with its type or
    /// `character` and `bit` with `varying` before it.
    fn modifier_at(&self, name: &Token) -> usize {
        if matches!(self.peek(), Token::Dot) {
            return self.pos + 2;
        }
        let varying = is_word(Some(name), &["character", "bit"])
            && is_word(self.tokens.get(self.pos), &["varying"]);
        self.pos + usize::from(varying)
    }

    /// The token after the parentheses at `open`: signed numbers, or for a type that
    /// `takes_one` whatever they balance around, refused later at what is no number.
    fn modifier_end(&self, open: usize, takes_one: bool) -> Option<usize> {
        if !takes_one {
            return self.typmod_numbers(open).map(|(_, width)| open + width);
        }
        let mut depth = 0usize;
        for (i, token) in self.tokens.iter().enumerate().skip(open) {
            match token {
                Token::LParen => depth += 1,
                Token::RParen if depth == 1 => return Some(i + 1),
                Token::RParen => depth -= 1,
                _ => {}
            }
        }
        None
    }
}
