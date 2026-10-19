//! `CREATE COLLATION`, `ALTER COLLATION` and `DROP COLLATION`.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::{ParseError, Parser, unreserved_keyword_text};
use crate::ast::{AlterObjectKind, Statement};
use crate::lexer::Token;

impl Parser {
    /// At `COLLATION`, after `CREATE`.
    pub(super) fn parse_create_collation(&mut self) -> Result<Statement, ParseError> {
        self.advance();
        let if_not_exists = self.consume_if_not_exists();
        let name = self.object_name()?;
        if matches!(self.peek(), Token::From) {
            self.advance();
            let from = self.object_name()?;
            return Ok(Statement::CreateCollation {
                name,
                if_not_exists,
                options: Vec::new(),
                from: Some(from),
            });
        }
        if !matches!(self.advance(), Token::LParen) {
            return Err(self.err(String::from("expected ( or FROM")));
        }
        let mut options = Vec::new();
        loop {
            let key = match self.advance() {
                Token::Ident(s) | Token::QuotedIdent(s) => s.to_ascii_lowercase(),
                other => match unreserved_keyword_text(&other) {
                    Some(s) => s.to_ascii_lowercase(),
                    None => {
                        return Err(self.err(alloc::format!("expected an option, got {other:?}")));
                    }
                },
            };
            if !matches!(self.advance(), Token::Eq) {
                return Err(self.err(String::from("expected =")));
            }
            let value = match self.advance() {
                Token::String(s) | Token::Ident(s) | Token::QuotedIdent(s) => s,
                Token::True => String::from("true"),
                Token::False => String::from("false"),
                other => match unreserved_keyword_text(&other) {
                    Some(s) => s,
                    None => other_text(&other).ok_or_else(|| {
                        self.err(alloc::format!("expected a value, got {other:?}"))
                    })?,
                },
            };
            options.push((key, value));
            match self.advance() {
                Token::Comma => {}
                Token::RParen => break,
                other => return Err(self.err(alloc::format!("expected , or ), got {other:?}"))),
            }
        }
        Ok(Statement::CreateCollation {
            name,
            if_not_exists,
            options,
            from: None,
        })
    }

    /// After `ALTER COLLATION`.
    pub(super) fn parse_alter_collation(&mut self) -> Result<Statement, ParseError> {
        let kind = AlterObjectKind::Collation;
        let name = self.object_name()?;
        if self.peek_keyword_ident("refresh") {
            self.advance();
            self.expect_keyword_ident("version")?;
            return Ok(Statement::RefreshCollationVersion(name));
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
            let schema = self.expect_ident_like()?;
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

    /// At `COLLATION`, after `DROP`.
    pub(super) fn parse_drop_collation(&mut self) -> Result<Statement, ParseError> {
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
            kind: AlterObjectKind::Collation,
            names,
            if_exists,
            cascade,
        })
    }
}

/// A number written as an option value.
fn other_text(tok: &Token) -> Option<String> {
    match tok {
        Token::Integer(n) => Some(n.to_string()),
        Token::Numeric(s) => Some(s.clone()),
        _ => None,
    }
}
