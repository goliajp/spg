//! `COPY`, of a table or of a query.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::{format, vec};

use super::{ParseError, Parser};
use crate::ast::Statement;
use crate::lexer::Token;

impl Parser {
    /// `COPY`, the cursor at the word.
    #[inline(never)]
    pub(super) fn parse_copy(&mut self) -> Result<Statement, ParseError> {
        if matches!(self.tokens.get(self.pos + 1), Some(Token::LParen)) {
            self.parse_copy_query()
        } else {
            self.parse_copy_table()
        }
    }

    /// `COPY t [(cols)] { FROM | TO } …`: the file endpoints, and the client's, whose FROM data
    /// arrives out of band.
    fn parse_copy_table(&mut self) -> Result<Statement, ParseError> {
        self.advance(); // COPY
        let (table, table_qualified) = self.expect_relation_ref()?;
        let columns = if matches!(self.peek(), Token::LParen) {
            self.advance();
            let mut cols = vec![self.expect_ident_like()?];
            while matches!(self.peek(), Token::Comma) {
                self.advance();
                cols.push(self.expect_ident_like()?);
            }
            if !matches!(self.peek(), Token::RParen) {
                return Err(self.err(format!(
                    "expected ')' after COPY column list, got {:?}",
                    self.peek()
                )));
            }
            self.advance();
            Some(cols)
        } else {
            None
        };
        if columns.is_none()
            && matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("statement"))
            && matches!(self.tokens.get(self.pos + 1),
                Some(Token::Ident(s)) if s.eq_ignore_ascii_case("triggers"))
        {
            self.advance();
            self.advance();
            let before = match self.advance() {
                Token::Ident(s) if s.eq_ignore_ascii_case("before") => true,
                Token::Ident(s) if s.eq_ignore_ascii_case("after") => false,
                other => {
                    return Err(self.err(format!("expected BEFORE or AFTER, got {other:?}")));
                }
            };
            return Ok(Statement::CopyStatementTriggers {
                table,
                table_qualified,
                before,
            });
        }
        // `COPY t FROM '<path>'`: the file endpoint; FROM STDIN's data arrives out of band
        if matches!(self.peek(), Token::From)
            && matches!(self.tokens.get(self.pos + 1), Some(Token::String(_)))
        {
            self.advance(); // FROM
            let Token::String(path) = self.advance() else {
                unreachable!()
            };
            let options = self.parse_copy_to_options()?;
            return Ok(Statement::CopyFromFile {
                table,
                table_qualified,
                columns,
                path,
                options,
            });
        }
        if matches!(self.peek(), Token::From)
            && matches!(self.tokens.get(self.pos + 1),
                Some(Token::Ident(s)) if s.eq_ignore_ascii_case("stdin"))
        {
            self.advance(); // FROM
            self.advance(); // STDIN
            let options = self.parse_copy_to_options()?;
            return Ok(Statement::CopyFromStdin {
                table,
                table_qualified,
                columns,
                options,
            });
        }
        if !matches!(self.peek(), Token::To) {
            return Err(self.err(format!("COPY: expected FROM or TO, got {:?}", self.peek())));
        }
        self.advance();
        if matches!(self.peek(), Token::String(_)) {
            let Token::String(path) = self.advance() else {
                unreachable!()
            };
            let options = self.parse_copy_to_options()?;
            return Ok(Statement::CopyToFile {
                table,
                table_qualified,
                columns,
                query: None,
                path,
                options,
            });
        }
        if !matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("stdout")) {
            return Err(self.err(format!(
                "COPY TO supports STDOUT only (no file endpoints), got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let options = self.parse_copy_to_options()?;
        Ok(Statement::CopyTo {
            table,
            table_qualified,
            columns,
            query: None,
            options,
        })
    }

    /// `COPY (<query>) TO { STDOUT | '<path>' } [WITH (…)]`.
    fn parse_copy_query(&mut self) -> Result<Statement, ParseError> {
        self.advance(); // COPY
        self.advance(); // (
        let query = self.parse_copy_query_body()?;
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(format!(
                "expected ')' after COPY query, got {:?}",
                self.peek()
            )));
        }
        self.advance(); // )
        if !matches!(self.peek(), Token::To) {
            return Err(self.err(format!(
                "COPY (query): only TO STDOUT is supported, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        if matches!(self.peek(), Token::String(_)) {
            let Token::String(path) = self.advance() else {
                unreachable!()
            };
            let options = self.parse_copy_to_options()?;
            return Ok(Statement::CopyToFile {
                table: String::new(),
                table_qualified: false,
                columns: None,
                query: Some(Box::new(query)),
                path,
                options,
            });
        }
        if !matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("stdout")) {
            return Err(self.err(format!(
                "COPY (query): TO supports STDOUT only, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let options = self.parse_copy_to_options()?;
        Ok(Statement::CopyTo {
            table: String::new(),
            table_qualified: false,
            columns: None,
            query: Some(Box::new(query)),
            options,
        })
    }
}
