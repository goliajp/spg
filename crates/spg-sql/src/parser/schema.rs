//! `CREATE SCHEMA`.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::{CastTarget, CreateSchemaStatement, Statement};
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

    /// A cast target, schema-qualified or not. `pg_catalog.X` is the
    /// built-in X (pg_dump qualifies every cast: `::pg_catalog.regproc`);
    /// a built-in otherwise matches on its bare name, as does `public.X`.
    /// Another schema is kept — `'a'::fs.e` names fs's type and no other;
    /// it was read as a field `e` of a cast to a type called `fs`.
    pub(super) fn parse_cast_target(&mut self) -> Result<CastTarget, ParseError> {
        let qualified = !self.mysql_dialect
            && matches!(self.peek(), Token::Ident(_) | Token::QuotedIdent(_))
            && matches!(self.tokens.get(self.pos + 1), Some(Token::Dot))
            && matches!(
                self.tokens.get(self.pos + 2),
                Some(Token::Ident(_) | Token::QuotedIdent(_))
            );
        let schema = if qualified {
            let schema = self.expect_one_ident()?;
            self.advance();
            Some(schema)
        } else {
            None
        };
        let target = self.parse_cast_target_bare()?;
        Ok(match (schema, target) {
            // `public`'s key is the bare name; a cast evaluated with no
            // catalog at hand (a column default) reads that too.
            (Some(s), CastTarget::Named(n))
                if !s.eq_ignore_ascii_case("pg_catalog") && !s.eq_ignore_ascii_case("public") =>
            {
                CastTarget::Named(alloc::format!("{s}{}{n}", crate::namespace::SEP))
            }
            (_, target) => target,
        })
    }
}
