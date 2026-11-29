//! The column list of a table-level key. MySQL lets a string column carry a
//! prefix length there, `UNIQUE (a(2), b)`, which keys the first n
//! characters; PostgreSQL has no such part.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::lexer::Token;

impl Parser {
    /// The key's columns and, under MySQL, each one's prefix length (empty
    /// when none has one).
    pub(super) fn parse_key_part_list(
        &mut self,
        ctx: &str,
    ) -> Result<(Vec<String>, Vec<Option<u32>>), ParseError> {
        if !self.mysql_dialect {
            return Ok((self.parse_paren_ident_list(ctx)?, Vec::new()));
        }
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err(alloc::format!(
                "expected '(' after {ctx}, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let (mut columns, mut prefixes) = (Vec::new(), Vec::new());
        loop {
            columns.push(self.expect_ident_like()?);
            prefixes.push(self.key_part_prefix()?);
            match self.advance() {
                Token::Comma => {}
                Token::RParen => break,
                other => {
                    return Err(self.err(alloc::format!(
                        "expected ',' or ')' in {ctx} list, got {other:?}"
                    )));
                }
            }
        }
        if prefixes.iter().all(Option::is_none) {
            prefixes.clear();
        }
        Ok((columns, prefixes))
    }

    fn key_part_prefix(&mut self) -> Result<Option<u32>, ParseError> {
        if !matches!(self.peek(), Token::LParen) {
            return Ok(None);
        }
        self.advance();
        let n = match self.advance() {
            Token::Integer(n) => u32::try_from(n).ok(),
            _ => None,
        };
        let Some(n) = n else {
            return Err(self.err(String::from("expected a prefix length")));
        };
        if !matches!(self.advance(), Token::RParen) {
            return Err(self.err(String::from("expected ')' after a prefix length")));
        }
        Ok(Some(n))
    }
}
