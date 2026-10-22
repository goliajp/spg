//! `COMMENT ON`.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser, unreserved_keyword_text};
use crate::ast::Statement;
use crate::lexer::Token;

impl Parser {
    /// `COMMENT ON <kind> <name> IS { 'text' | NULL }` for the kinds SPG
    /// keeps comments on; any other is swallowed as a no-op, so a pg_dump
    /// tail still loads.
    pub(super) fn parse_comment_on(&mut self) -> Result<Statement, ParseError> {
        let start = self.pos;
        self.advance(); // COMMENT
        if !matches!(self.peek(), Token::On) {
            self.pos = start;
            self.consume_until_statement_boundary();
            return Ok(Statement::Empty);
        }
        self.advance(); // ON
        let mut kind = match self.peek() {
            Token::Ident(s) | Token::QuotedIdent(s) => s.to_ascii_lowercase(),
            Token::Table => "table".into(),
            // 8.0.3 — INDEX is a keyword token, not an identifier, so
            // `COMMENT ON INDEX` fell to the arm below and became a no-op
            // that reported success. A dump carries every index comment.
            Token::Index => "index".into(),
            _ => {
                self.consume_until_statement_boundary();
                return Ok(Statement::Empty);
            }
        };
        if !matches!(
            kind.as_str(),
            "table"
                | "column"
                | "index"
                | "view"
                | "sequence"
                | "schema"
                | "type"
                | "domain"
                | "database"
                | "function"
                | "materialized"
                | "conversion"
                | "collation"
                | "aggregate"
                | "language"
                | "role"
                | "constraint"
                | "trigger"
                | "large"
        ) && !self.at_ts_configuration()
        {
            self.consume_until_statement_boundary();
            return Ok(Statement::Empty);
        }
        self.advance(); // the kind keyword
        if kind == "materialized" {
            self.expect_keyword_ident("view")?;
        } else if kind == "text" {
            self.advance();
            self.advance();
            kind = String::from("text search configuration");
        }
        if matches!(kind.as_str(), "constraint" | "trigger") {
            return self.comment_on_member(kind);
        }
        if kind == "large" {
            self.expect_keyword_ident("object")?;
            let name = match self.advance() {
                Token::Integer(n) => alloc::format!("{n}"),
                other => {
                    return Err(
                        self.err(alloc::format!("expected large object oid, got {other:?}"))
                    );
                }
            };
            let comment = self.comment_text()?;
            let kind = String::from("large object");
            return Ok(Statement::CommentOn {
                kind,
                name,
                args: None,
                comment,
            });
        }
        let name = self.comment_object_name(&kind)?;
        // `COMMENT ON FUNCTION f(int, text)`: the signature picks the overload
        let args = if matches!(self.peek(), Token::LParen) && kind == "function" {
            Some(self.parse_function_signature_types()?)
        } else if matches!(self.peek(), Token::LParen) && kind == "aggregate" {
            self.advance();
            let (args, order_by) = self.aggregate_signature()?;
            Some([args.unwrap_or_default(), order_by.unwrap_or_default()].concat())
        } else {
            None
        };
        let comment = self.comment_text()?;
        Ok(Statement::CommentOn {
            kind,
            name,
            args,
            comment,
        })
    }

    /// `CONSTRAINT c ON [DOMAIN] owner` or `TRIGGER t ON owner`, past the
    /// kind keyword: the owner goes in `name`, the member's name in `args`.
    fn comment_on_member(&mut self, mut kind: String) -> Result<Statement, ParseError> {
        let member = self.comment_name_parts()?.join(".");
        if !matches!(self.peek(), Token::On) {
            return Err(self.err(alloc::format!("expected ON, got {:?}", self.peek())));
        }
        self.advance();
        let owner_kind = if kind == "constraint"
            && matches!(self.peek(), Token::Ident(k) if k.eq_ignore_ascii_case("domain"))
        {
            self.advance();
            kind = String::from("domain constraint");
            "domain"
        } else {
            "table"
        };
        let name = self.comment_object_name(owner_kind)?;
        let comment = self.comment_text()?;
        Ok(Statement::CommentOn {
            kind,
            name,
            args: Some(alloc::vec![member]),
            comment,
        })
    }

    /// The dotted name from raw tokens: `COMMENT ON COLUMN t.c` has a dot
    /// that is not a schema's.
    fn comment_name_parts(&mut self) -> Result<Vec<String>, ParseError> {
        let mut parts: Vec<String> = Vec::new();
        loop {
            match self.advance() {
                Token::Ident(s) | Token::QuotedIdent(s) => parts.push(s),
                other if unreserved_keyword_text(&other).is_some() => {
                    parts.push(unreserved_keyword_text(&other).unwrap());
                }
                other => {
                    return Err(ParseError {
                        message: alloc::format!("expected identifier, got {other:?}"),
                        token_pos: self.consumed_pos(),
                        body_pos: None,
                    });
                }
            }
            if matches!(self.peek(), Token::Dot) {
                self.advance();
            } else {
                return Ok(parts);
            }
        }
    }

    /// The name of the object `kind` is commented on, as a key where the
    /// kind's schema is part of its identity.
    fn comment_object_name(&mut self, kind: &str) -> Result<String, ParseError> {
        let mut parts = self.comment_name_parts()?;
        // COLUMN wants `table.column`; every other kind wants a bare name.
        let want = if kind == "column" { 2 } else { 1 };
        // 9.0.2 (C9) — a RELATION's schema is part of its identity:
        // `COMMENT ON TABLE sa.t` landed on `public.t`.
        let relation_kind = matches!(
            kind,
            "table"
                | "view"
                | "sequence"
                | "index"
                | "column"
                | "materialized"
                | "foreign"
                | "type"
                | "domain"
                | "function"
                | "conversion"
                | "collation"
                | "text search configuration"
                | "aggregate"
        );
        let schema = (relation_kind && !self.mysql_dialect && parts.len() > want)
            .then(|| parts[parts.len() - want - 1].clone());
        while parts.len() > want {
            parts.remove(0);
        }
        // 9.2.0 — a written `public` (or catalog schema) is kept for every
        // kind, as pg_dump writes it under an empty search path
        if let Some(schema) = schema {
            parts[0] = crate::namespace::written_relation_key(&schema, &parts[0]);
        }
        Ok(parts.join("."))
    }

    /// `IS { 'text' | NULL }`
    fn comment_text(&mut self) -> Result<Option<String>, ParseError> {
        if !matches!(self.peek(), Token::Is) {
            self.expect_keyword_ident("is")?;
        } else {
            self.advance();
        }
        match self.peek() {
            Token::Null => {
                self.advance();
                Ok(None)
            }
            _ => Ok(Some(self.expect_string_literal()?)),
        }
    }
}
