//! `CREATE [DEFAULT] CONVERSION`, `ALTER CONVERSION` and `DROP CONVERSION`.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{AlterObjectKind, Statement};
use crate::lexer::Token;

impl Parser {
    /// A schema object's name; a written schema is kept even when it is
    /// `public`, which a relation key would drop.
    pub(super) fn object_name(&mut self) -> Result<String, ParseError> {
        let first = self.expect_one_ident()?;
        if !matches!(self.peek(), Token::Dot) {
            return Ok(first);
        }
        self.advance();
        let name = self.expect_one_ident()?;
        Ok(alloc::format!("{first}{}{name}", crate::namespace::SEP))
    }

    pub(super) fn expect_token(&mut self, want: &Token, shown: &str) -> Result<(), ParseError> {
        if self.peek() == want {
            self.advance();
            return Ok(());
        }
        Err(self.err(alloc::format!("expected {shown}, got {:?}", self.peek())))
    }

    /// At `CONVERSION`, or at `DEFAULT` before it, after `CREATE`.
    pub(super) fn parse_create_conversion(&mut self) -> Result<Statement, ParseError> {
        let is_default = matches!(self.peek(), Token::Default);
        if is_default {
            self.advance();
        }
        self.expect_keyword_ident("conversion")?;
        let name = self.object_name()?;
        self.expect_token(&Token::For, "FOR")?;
        let source = self.expect_string_literal()?;
        self.expect_token(&Token::To, "TO")?;
        let destination = self.expect_string_literal()?;
        self.expect_token(&Token::From, "FROM")?;
        let function = self.expect_routine_name()?;
        Ok(Statement::CreateConversion {
            name,
            is_default,
            source,
            destination,
            function,
        })
    }

    /// After `ALTER CONVERSION`.
    pub(super) fn parse_alter_conversion(&mut self) -> Result<Statement, ParseError> {
        let kind = AlterObjectKind::Conversion;
        let name = self.object_name()?;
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

    /// At `CONVERSION`, after `DROP`.
    pub(super) fn parse_drop_conversion(&mut self) -> Result<Statement, ParseError> {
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
            kind: AlterObjectKind::Conversion,
            names,
            if_exists,
            cascade,
        })
    }
}
