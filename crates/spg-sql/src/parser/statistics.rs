//! `CREATE STATISTICS`, `DROP STATISTICS` and the `ALTER STATISTICS` forms.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{AlterObjectKind, Expr, SrcToken, Statement, StatisticsKey};
use crate::lexer::Token;

mod cast_keys;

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
        self.parse_statistics_alias()?;
        Ok(Statement::CreateStatistics {
            name,
            if_not_exists,
            kinds,
            columns,
            table,
        })
    }

    fn parse_statistics_column(&mut self) -> Result<StatisticsKey, ParseError> {
        if !matches!(self.peek(), Token::LParen) {
            let name = if self.older_release || self.mysql_dialect {
                self.expect_ident_like()?
            } else {
                let name = self.expect_one_ident()?;
                if matches!(self.peek(), Token::Dot) {
                    while matches!(self.peek(), Token::Dot) {
                        self.advance();
                        self.expect_one_ident()?;
                    }
                    return Err(self.err("expected a parenthesized statistics key".into()));
                }
                name
            };
            return Ok(StatisticsKey::Name(name));
        }
        if let Some(key) = self.parse_qualified_statistics_column()? {
            return Ok(key);
        }
        let unsupported = self.err(String::from(
            "CREATE STATISTICS supports only plain column keys",
        ));
        let token = SrcToken::at(self.pos);
        match self.parse_paren_expr("statistics key")? {
            Expr::Column(c) if c.qualifier.is_none() && !c.token.is_whole_row() => {
                Ok(StatisticsKey::Parenthesized {
                    qualifier: Vec::new(),
                    name: c.name,
                    token: c.token,
                })
            }
            expr @ Expr::Cast { .. } if !self.mysql_dialect => {
                self.statistics_cast_key(expr, token).ok_or(unsupported)
            }
            _ => Err(unsupported),
        }
    }

    fn parse_qualified_statistics_column(&mut self) -> Result<Option<StatisticsKey>, ParseError> {
        let start = self.pos;
        let mut token = start;
        while matches!(self.tokens.get(token), Some(Token::LParen)) {
            token += 1;
        }
        if !matches!(self.tokens.get(token + 1), Some(Token::Dot)) {
            return Ok(None);
        }
        let last_consumed = self.last_consumed;
        let parentheses = token - start;
        self.pos = token;
        let mut parts = alloc::vec![self.expect_one_ident()?];
        while matches!(self.peek(), Token::Dot) {
            self.advance();
            let Ok(part) = self.expect_one_ident() else {
                self.pos = start;
                self.last_consumed = last_consumed;
                return Ok(None);
            };
            parts.push(part);
        }
        if !(0..parentheses).all(|n| matches!(self.tokens.get(self.pos + n), Some(Token::RParen))) {
            self.pos = start;
            self.last_consumed = last_consumed;
            return Ok(None);
        }
        if parts.len() > 4 {
            return Err(self.err_at(token, "improper qualified statistics key".into()));
        }
        for _ in 0..parentheses {
            self.advance();
        }
        let name = parts.pop().expect("read at least one identifier");
        Ok(Some(StatisticsKey::Parenthesized {
            qualifier: parts,
            name,
            token: SrcToken::at(token),
        }))
    }

    fn parse_statistics_alias(&mut self) -> Result<(), ParseError> {
        // the alias is accepted in FROM but does not enter the statistics key scope
        if self.parse_optional_alias()?.is_some() && matches!(self.peek(), Token::LParen) {
            self.advance();
            loop {
                self.expect_one_ident()?;
                if !matches!(self.peek(), Token::Comma) {
                    break;
                }
                self.advance();
            }
            self.expect_token(&Token::RParen, ")")?;
        }
        Ok(())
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
