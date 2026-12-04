//! MySQL's `LOCK TABLES` and `UNLOCK TABLES`.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::Statement;
use crate::lexer::Token;

impl Parser {
    /// After LOCK in a MySQL session: `TABLE[S] name [[AS] alias] READ [LOCAL] | WRITE, …`.
    pub(super) fn mysql_lock_tables(&mut self) -> Result<Statement, ParseError> {
        if matches!(self.peek(), Token::Table | Token::Tables) {
            self.advance();
        }
        let mut tables: Vec<(String, bool)> = Vec::new();
        loop {
            let name = self.expect_relation_name()?;
            // an alias is accepted and the table locked under its own name
            if matches!(self.peek(), Token::As) {
                self.advance();
                self.expect_one_ident()?;
            } else if !["read", "write", "low_priority"]
                .iter()
                .any(|w| self.at_word(w))
            {
                if let Token::Ident(_) | Token::QuotedIdent(_) = self.peek() {
                    self.advance();
                }
            }
            let write = if self.at_word("write") {
                true
            } else if self.at_word("read") {
                false
            } else {
                return Err(self.err(String::from("expected READ or WRITE")));
            };
            self.advance();
            if !write && self.at_word("local") {
                self.advance();
            }
            tables.push((name, write));
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
        }
        if !matches!(self.peek(), Token::Eof | Token::Semicolon) {
            return Err(self.err(String::from("unexpected text after LOCK TABLES")));
        }
        Ok(Statement::MysqlLockTables(tables))
    }

    /// After UNLOCK in a MySQL session: `TABLE[S]`.
    pub(super) fn mysql_unlock_tables(&mut self) -> Result<Statement, ParseError> {
        if !matches!(self.peek(), Token::Table | Token::Tables) {
            return Err(self.err(String::from("expected TABLES after UNLOCK")));
        }
        self.advance();
        Ok(Statement::MysqlUnlockTables)
    }
}
