//! A CREATE TABLE's PRIMARY KEY clauses, and the INHERITS list after its columns.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::lexer::Token;

impl Parser {
    /// A PRIMARY KEY of table `table` written at token `at`. PostgreSQL
    /// refuses a second one, column or table constraint alike, pointing at
    /// it; the MySQL dialect keeps its own handling. A release before 9.2.0
    /// took both as one key, and a statement it logged replays as it ran.
    pub(super) fn note_primary_key(
        &self,
        at: usize,
        seen: &mut bool,
        table: &str,
    ) -> Result<(), ParseError> {
        if *seen && !self.mysql_dialect && !self.older_release {
            return Err(self.err_at(
                at,
                alloc::format!(
                    "multiple primary keys for table \"{}\" are not allowed",
                    crate::namespace::relname(table)
                ),
            ));
        }
        *seen = true;
        Ok(())
    }

    /// `INHERITS (p1, p2)` after a CREATE TABLE's columns; empty without one.
    pub(super) fn parse_inherits(&mut self) -> Result<Vec<String>, ParseError> {
        let mut inherits = Vec::new();
        if !matches!(self.peek(), Token::Ident(k) | Token::QuotedIdent(k)
            if k.eq_ignore_ascii_case("inherits"))
        {
            return Ok(inherits);
        }
        self.advance();
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err(alloc::format!(
                "expected ( after INHERITS, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        loop {
            inherits.push(self.expect_relation_name()?);
            if matches!(self.peek(), Token::Comma) {
                self.advance();
                continue;
            }
            break;
        }
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(alloc::format!(
                "expected ) closing INHERITS, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        Ok(inherits)
    }
}
