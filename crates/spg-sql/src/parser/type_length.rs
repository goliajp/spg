//! A string or bit type declared with length 0 is refused at the type's
//! name with PostgreSQL's 22023 message (18.6). A cast to one is judged by
//! the engine, for a client's statement only: releases before 9.2.0 read
//! it as the unbounded type and stored or logged text may hold it.

use super::{ParseError, Parser};
use crate::lexer::Token;

impl Parser {
    /// Refuse `(0)` coming next after the type `name` (lower-cased) written
    /// at token `at`, for a type that needs a length of at least 1; MySQL
    /// takes a length of 0.
    pub(super) fn zero_length_ahead(&self, at: usize, name: &str) -> Result<(), ParseError> {
        let ahead = (self.tokens.get(self.pos), self.tokens.get(self.pos + 1));
        if self.mysql_dialect || !matches!(ahead, (Some(Token::LParen), Some(Token::Integer(0)))) {
            return Ok(());
        }
        let shown = match name {
            "varchar" => "varchar",
            "char" | "character" | "bpchar" => "char",
            "bit" => "bit",
            "varbit" => "varbit",
            _ => return Ok(()),
        };
        let message = alloc::format!("length for type {shown} must be at least 1");
        Err(self.err_at(at, message))
    }
}
