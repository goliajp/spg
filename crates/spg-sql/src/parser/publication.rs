//! `CREATE PUBLICATION` and `ALTER PUBLICATION`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{
    AlterObjectKind, AlterPublicationAction, AlterPublicationStatement, CreatePublicationStatement,
    CreateSubscriptionStatement, PublicationObject, PublicationOption, PublicationScope,
    PublicationTable, SrcToken, Statement,
};
use crate::lexer::Token;

/// What a bare name in an object list continues.
#[derive(Clone, Copy)]
enum Kind {
    Table,
    Schema,
}

impl Parser {
    /// After `CREATE PUBLICATION`.
    pub(super) fn parse_create_publication_after_keyword(
        &mut self,
    ) -> Result<Statement, ParseError> {
        let name = self.expect_ident_or_string()?;
        let scope = if matches!(self.peek(), Token::For) {
            self.advance();
            if matches!(self.peek(), Token::All) {
                self.advance();
                if !matches!(self.peek(), Token::Tables) {
                    return Err(self.err(format!(
                        "expected TABLES after FOR ALL, got {:?}",
                        self.peek()
                    )));
                }
                self.advance();
                if matches!(self.peek(), Token::Except) {
                    self.advance();
                    let mut tables = alloc::vec![self.expect_relation_name()?];
                    while matches!(self.peek(), Token::Comma) {
                        self.advance();
                        tables.push(self.expect_relation_name()?);
                    }
                    PublicationScope::AllTablesExcept(tables)
                } else {
                    PublicationScope::AllTables
                }
            } else {
                PublicationScope::Objects(self.parse_publication_objects()?)
            }
        } else {
            PublicationScope::Objects(Vec::new())
        };
        let options = if self.peek_keyword_ident("with") {
            self.advance();
            self.parse_publication_options()?
        } else {
            Vec::new()
        };
        Ok(Statement::CreatePublication(CreatePublicationStatement {
            name,
            scope,
            options,
        }))
    }

    /// After `CREATE SUBSCRIPTION`: `name CONNECTION 'conn' PUBLICATION p
    /// [, …] [WITH (option [= value], …)]`.
    pub(super) fn parse_create_subscription_after_keyword(
        &mut self,
    ) -> Result<Statement, ParseError> {
        let name = self.expect_ident_or_string()?;
        if !matches!(self.peek(), Token::Connection) {
            return Err(self.err(format!(
                "expected CONNECTION after CREATE SUBSCRIPTION <name>, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let conn_str = self.expect_string_literal()?;
        if !matches!(self.peek(), Token::Publication) {
            return Err(self.err(format!(
                "expected PUBLICATION after CONNECTION '<conn>', got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let mut publications = alloc::vec![self.expect_ident_like()?];
        while matches!(self.peek(), Token::Comma) {
            self.advance();
            publications.push(self.expect_ident_like()?);
        }
        let options = if self.peek_keyword_ident("with") {
            self.advance();
            self.parse_publication_options()?
        } else {
            Vec::new()
        };
        Ok(Statement::CreateSubscription(CreateSubscriptionStatement {
            name,
            conn_str,
            publications,
            options,
        }))
    }

    /// After `ALTER SUBSCRIPTION`: `name OWNER TO role`, the form a dump writes.
    pub(super) fn parse_alter_subscription(&mut self) -> Result<Statement, ParseError> {
        let name = self.expect_ident_like()?;
        if !self.peek_keyword_ident("owner") {
            return Err(self.err(format!("syntax error at or near {:?}", self.peek())));
        }
        let role = self.parse_owner_to_role()?;
        Ok(Statement::AlterObjectOwner {
            if_exists: false,
            kind: AlterObjectKind::Subscription,
            name,
            args: None,
            role,
        })
    }

    /// After `ALTER PUBLICATION`.
    pub(super) fn parse_alter_publication(&mut self) -> Result<Statement, ParseError> {
        let name = self.expect_ident_like()?;
        let kind = AlterObjectKind::Publication;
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
        if self.peek_keyword_ident("owner") {
            let role = self.parse_owner_to_role()?;
            return Ok(Statement::AlterObjectOwner {
                if_exists: false,
                kind,
                name,
                args: None,
                role,
            });
        }
        let action = if self.peek_keyword_ident("add") {
            self.advance();
            AlterPublicationAction::Add(self.parse_publication_objects()?)
        } else if matches!(self.peek(), Token::Drop) {
            self.advance();
            AlterPublicationAction::Drop(self.parse_publication_objects()?)
        } else if self.peek_keyword_ident("set") {
            self.advance();
            if matches!(self.peek(), Token::LParen) {
                AlterPublicationAction::Options(self.parse_publication_options()?)
            } else {
                AlterPublicationAction::Set(self.parse_publication_objects()?)
            }
        } else {
            return Err(self.err(format!("syntax error at or near {:?}", self.peek())));
        };
        Ok(Statement::AlterPublication(AlterPublicationStatement {
            name,
            action,
        }))
    }

    /// `TABLE …` and `TABLES IN SCHEMA …` elements, comma-separated; a bare
    /// name continues the kind before it.
    fn parse_publication_objects(&mut self) -> Result<Vec<PublicationObject>, ParseError> {
        let mut out = Vec::new();
        let mut kind = None;
        loop {
            if matches!(self.peek(), Token::Table) {
                self.advance();
                kind = Some(Kind::Table);
            } else if matches!(self.peek(), Token::Tables) {
                self.advance();
                if !matches!(self.peek(), Token::In) {
                    return Err(self.err(String::from("invalid publication object list")));
                }
                self.advance();
                self.expect_keyword_ident("schema")?;
                kind = Some(Kind::Schema);
            }
            out.push(match kind {
                Some(Kind::Table) => PublicationObject::Table(self.parse_publication_table()?),
                Some(Kind::Schema) => PublicationObject::Schema(self.parse_publication_schema()?),
                None => {
                    return Err(self.err(String::from("invalid publication object list")));
                }
            });
            if !matches!(self.peek(), Token::Comma) {
                return Ok(out);
            }
            self.advance();
        }
    }

    fn parse_publication_schema(&mut self) -> Result<Option<String>, ParseError> {
        if self.peek_keyword_ident("current_schema") {
            self.advance();
            return Ok(None);
        }
        self.expect_ident_like().map(Some)
    }

    /// `[ONLY] t [*] [(col, …)] [WHERE (expr)]`.
    fn parse_publication_table(&mut self) -> Result<PublicationTable, ParseError> {
        let only = self.peek_keyword_ident("only");
        if only {
            self.advance();
        }
        let name = self.expect_relation_name()?;
        if !only && matches!(self.peek(), Token::Star) {
            self.advance();
        }
        let columns = if matches!(self.peek(), Token::LParen) {
            self.advance();
            let mut cols = alloc::vec![self.expect_ident_like()?];
            while matches!(self.peek(), Token::Comma) {
                self.advance();
                cols.push(self.expect_ident_like()?);
            }
            self.close_paren()?;
            Some(cols)
        } else {
            None
        };
        let (filter, filter_at) = if matches!(self.peek(), Token::Where) {
            self.advance();
            if !matches!(self.peek(), Token::LParen) {
                return Err(self.err(format!("syntax error at or near {:?}", self.peek())));
            }
            self.advance();
            let at = SrcToken::at(self.pos);
            let e = self.parse_expr(0)?;
            self.close_paren()?;
            (Some(alloc::boxed::Box::new(e)), at)
        } else {
            (None, SrcToken::NONE)
        };
        Ok(PublicationTable {
            name,
            only,
            columns,
            filter,
            filter_at,
        })
    }

    /// `(name [= value], …)`; a value is kept as written, a string's quotes
    /// taken off.
    fn parse_publication_options(&mut self) -> Result<Vec<PublicationOption>, ParseError> {
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err(format!("syntax error at or near {:?}", self.peek())));
        }
        self.advance();
        let mut out = Vec::new();
        loop {
            let at = SrcToken::at(self.pos);
            let name = self.expect_ident_like()?.to_ascii_lowercase();
            let value = if matches!(self.peek(), Token::Eq) {
                self.advance();
                Some(match self.advance() {
                    Token::String(s) | Token::Ident(s) | Token::QuotedIdent(s) => s,
                    Token::Integer(n) => format!("{n}"),
                    Token::Numeric(n) => n,
                    Token::True => String::from("true"),
                    Token::False => String::from("false"),
                    Token::On => String::from("on"),
                    other => match crate::lexer::keyword_text(&other) {
                        Some(w) => String::from(w),
                        None => {
                            return Err(ParseError {
                                message: format!("syntax error at or near {other:?}"),
                                token_pos: self.consumed_pos(),
                                body_pos: None,
                            });
                        }
                    },
                })
            } else {
                None
            };
            out.push(PublicationOption { name, value, at });
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
        }
        self.close_paren()?;
        Ok(out)
    }

    fn close_paren(&mut self) -> Result<(), ParseError> {
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(format!("syntax error at or near {:?}", self.peek())));
        }
        self.advance();
        Ok(())
    }
}
