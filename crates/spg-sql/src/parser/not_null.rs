//! A table-level NOT NULL constraint, as PostgreSQL 18 writes one.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::lexer::Token;

impl Parser {
    /// A table-level `[CONSTRAINT name] NOT NULL col` (PG 18), consumed.
    pub(super) fn parse_not_null_constraint(
        &mut self,
    ) -> Result<Option<(Option<String>, String)>, ParseError> {
        let named = matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("constraint"));
        let at = if named { self.pos + 2 } else { self.pos };
        if !matches!(self.tokens.get(at), Some(Token::Not))
            || !matches!(self.tokens.get(at + 1), Some(Token::Null))
        {
            return Ok(None);
        }
        let name = if named {
            self.advance();
            Some(self.expect_ident_like()?)
        } else {
            None
        };
        self.advance(); // NOT
        self.advance(); // NULL
        Ok(Some((name, self.expect_ident_like()?)))
    }
}
