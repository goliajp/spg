//! `CREATE SCHEMA`.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::{CreateSchemaStatement, Statement};
use crate::lexer::Token;

impl Parser {
    /// `[IF NOT EXISTS] [name] [AUTHORIZATION role]`, after the keyword; one
    /// of the two must be there.
    pub(super) fn parse_create_schema_after_keyword(&mut self) -> Result<Statement, ParseError> {
        let if_not_exists = self.parse_if_not_exists();
        let is_authorization =
            |t: &Token| matches!(t, Token::Ident(s) if s.eq_ignore_ascii_case("authorization"));
        let name = if is_authorization(self.peek()) {
            None
        } else {
            Some(self.expect_ident_like()?)
        };
        let authorization = if is_authorization(self.peek()) {
            self.advance();
            Some(self.parse_role_spec()?)
        } else {
            None
        };
        if name.is_none() && authorization.is_none() {
            return Err(self.err(String::from("syntax error: expected a schema name")));
        }
        Ok(Statement::CreateSchema(CreateSchemaStatement {
            name,
            authorization,
            if_not_exists,
        }))
    }
}
