//! `CREATE STATISTICS`, `DROP STATISTICS` and the `ALTER STATISTICS` forms.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{AlterObjectKind, Expr, Statement};
use crate::lexer::Token;

impl Parser {
    /// At `STATISTICS`, after `CREATE`. The kinds are kept as written, for
    /// the engine to check.
    pub(super) fn parse_create_statistics(&mut self) -> Result<Statement, ParseError> {
        self.advance();
        let if_not_exists = self.consume_if_not_exists();
        let name = match self.peek() {
            Token::On | Token::LParen if !if_not_exists => None,
            _ => Some(self.object_name()?),
        };
        let mut kinds = Vec::new();
        if matches!(self.peek(), Token::LParen) {
            self.advance();
            loop {
                kinds.push(self.expect_ident_like()?.to_ascii_lowercase());
                if !matches!(self.peek(), Token::Comma) {
                    break;
                }
                self.advance();
            }
            self.expect_token(&Token::RParen, ")")?;
        }
        self.expect_token(&Token::On, "ON")?;
        let mut columns = Vec::new();
        loop {
            columns.push(self.parse_statistics_column()?);
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
        }
        self.expect_token(&Token::From, "FROM")?;
        let table = self.expect_relation_name()?;
        Ok(Statement::CreateStatistics {
            name,
            if_not_exists,
            kinds,
            columns,
            table,
        })
    }

    fn parse_statistics_column(&mut self) -> Result<String, ParseError> {
        if !matches!(self.peek(), Token::LParen) {
            return self.expect_ident_like();
        }
        let unsupported = self.err(String::from(
            "CREATE STATISTICS supports only plain column keys",
        ));
        match self.parse_paren_expr("statistics key")? {
            Expr::Column(c) if c.qualifier.is_none() && !c.token.is_whole_row() => Ok(c.name),
            _ => Err(unsupported),
        }
    }

    /// At `STATISTICS`, after `DROP`.
    pub(super) fn parse_drop_statistics(&mut self) -> Result<Statement, ParseError> {
        self.advance();
        let if_exists = self.consume_if_exists();
        let mut names = Vec::new();
        loop {
            names.push(self.object_name()?);
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
        }
        let cascade = self.consume_cascade_or_restrict();
        Ok(Statement::DropObjects {
            kind: AlterObjectKind::Statistics,
            names,
            if_exists,
            cascade,
        })
    }

    /// After `ALTER STATISTICS`. `IF EXISTS` belongs to `SET STATISTICS`
    /// alone, as in PostgreSQL's grammar.
    pub(super) fn parse_alter_statistics(&mut self) -> Result<Statement, ParseError> {
        let kind = AlterObjectKind::Statistics;
        let if_exists = self.consume_if_exists();
        let name = self.object_name()?;
        let set_target = self.peek_keyword_ident("set")
            && matches!(self.tokens.get(self.pos + 1),
                Some(Token::Ident(w)) if w.eq_ignore_ascii_case("statistics"));
        if set_target {
            self.advance();
            self.advance();
            let target =
                if self.peek_keyword_ident("default") || matches!(self.peek(), Token::Default) {
                    self.advance();
                    None
                } else {
                    Some(self.expect_signed_int()?)
                };
            return Ok(Statement::AlterStatisticsTarget {
                name,
                if_exists,
                target,
            });
        }
        if if_exists {
            return Err(self.err(alloc::format!("unexpected token {:?}", self.peek())));
        }
        if self.peek_keyword_ident("rename") {
            let new_name = self.parse_rename_to_name()?;
            return Ok(Statement::AlterObjectRename {
                if_exists: false,
                kind,
                name,
                args: None,
                new_name,
            });
        }
        if self.peek_keyword_ident("set") {
            self.advance();
            self.expect_keyword_ident("schema")?;
            let schema: String = self.expect_ident_like()?;
            return Ok(Statement::AlterObjectSetSchema {
                if_exists: false,
                kind,
                name,
                args: None,
                schema,
            });
        }
        let role = self.parse_owner_to_role()?;
        Ok(Statement::AlterObjectOwner {
            if_exists: false,
            kind,
            name,
            args: None,
            role,
        })
    }
}
