//! `CREATE CAST` and `DROP CAST`.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::{CreateCastStatement, DropCastStatement, Statement};
use crate::lexer::Token;

impl Parser {
    /// `(source AS target)`.
    fn parse_cast_pair(&mut self) -> Result<(String, String), ParseError> {
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err(String::from("expected ( after CAST")));
        }
        self.advance();
        let source = self.parse_signature_arg()?.ty;
        if !matches!(self.peek(), Token::As) {
            return Err(self.err(String::from("expected AS in CAST")));
        }
        self.advance();
        let target = self.parse_signature_arg()?.ty;
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(String::from("expected ) after CAST types")));
        }
        self.advance();
        Ok((source, target))
    }

    /// `CREATE CAST`, at CAST: `(src AS tgt) { WITH FUNCTION f[(args)] |
    /// WITHOUT FUNCTION | WITH INOUT } [AS ASSIGNMENT | AS IMPLICIT]`.
    pub(super) fn parse_create_cast(&mut self) -> Result<Statement, ParseError> {
        self.advance(); // CAST
        let (source, target) = self.parse_cast_pair()?;
        let word =
            |p: &Self, w: &str| matches!(p.peek(), Token::Ident(s) if s.eq_ignore_ascii_case(w));
        let (method, function) = if word(self, "without") {
            self.advance();
            self.expect_keyword_ident("function")?;
            (b'b', None)
        } else {
            self.expect_keyword_ident("with")?;
            if word(self, "inout") {
                self.advance();
                (b'i', None)
            } else {
                self.expect_keyword_ident("function")?;
                let name = self.expect_routine_name()?;
                let args = if matches!(self.peek(), Token::LParen) {
                    Some(self.parse_function_signature_types()?)
                } else {
                    None
                };
                (b'f', Some((name, args)))
            }
        };
        let context = if matches!(self.peek(), Token::As) {
            self.advance();
            if word(self, "assignment") {
                self.advance();
                b'a'
            } else {
                self.expect_keyword_ident("implicit")?;
                b'i'
            }
        } else {
            b'e'
        };
        Ok(Statement::CreateCast(CreateCastStatement {
            source,
            target,
            function,
            method,
            context,
        }))
    }

    /// `DROP CAST`, at CAST: `[IF EXISTS] (src AS tgt) [CASCADE | RESTRICT]`.
    pub(super) fn parse_drop_cast(&mut self) -> Result<Statement, ParseError> {
        self.advance(); // CAST
        let if_exists = self.consume_if_exists();
        let (source, target) = self.parse_cast_pair()?;
        let cascade = matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("cascade"));
        self.consume_until_statement_boundary();
        Ok(Statement::DropCast(DropCastStatement {
            source,
            target,
            if_exists,
            cascade,
        }))
    }
}
