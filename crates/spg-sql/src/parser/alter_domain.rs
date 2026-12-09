//! `ALTER DOMAIN name <action>`: its default, its NOT NULL and CHECK
//! constraints (added NOT VALID, validated, renamed, dropped by name), its
//! name, its schema and its owner.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::{AlterDomainAction as A, Statement};
use crate::lexer::Token;

impl Parser {
    pub(super) fn parse_alter_domain_after_keyword(&mut self) -> Result<Statement, ParseError> {
        let name = self.expect_routine_name()?;
        // DROP / SET / ADD lex as reserved keyword tokens, not idents.
        let kw = match self.peek() {
            Token::Ident(s) | Token::QuotedIdent(s) => s.to_ascii_lowercase(),
            Token::Drop => String::from("drop"),
            Token::Default => String::from("default"),
            other => {
                return Err(self.err(alloc::format!(
                    "expected an ALTER DOMAIN action, got {other:?}"
                )));
            }
        };
        // `OWNER TO <role>`, which pg_dump writes for every domain. The role
        // must exist; the owner is not recorded, as for SPG's other forms.
        if kw == "owner" {
            let role = self.parse_owner_to_role()?;
            return Ok(Statement::AlterObjectOwner {
                if_exists: false,
                kind: crate::ast::AlterObjectKind::Type,
                name,
                args: None,
                role,
            });
        }
        let action = match kw.as_str() {
            "add" => {
                self.advance();
                let cname = self.constraint_name()?;
                self.domain_constraint_added(cname)?
            }
            "drop" => {
                self.advance();
                self.domain_dropped()?
            }
            "set" => {
                self.advance();
                match self.peek() {
                    Token::Default => {
                        self.advance();
                        A::SetDefault(self.parse_expr(0)?)
                    }
                    Token::Not => {
                        self.not_null()?;
                        A::SetNotNull
                    }
                    Token::Ident(w) if w.eq_ignore_ascii_case("schema") => {
                        self.advance();
                        A::SetSchema(self.expect_ident_like()?)
                    }
                    other => {
                        return Err(self.err(alloc::format!(
                            "ALTER DOMAIN SET expects DEFAULT / NOT NULL / SCHEMA, got {other:?}"
                        )));
                    }
                }
            }
            "validate" => {
                self.advance();
                self.expect_domain_word("constraint")?;
                A::ValidateConstraint(self.expect_ident_like()?)
            }
            "rename" => {
                self.advance();
                match self.constraint_name()? {
                    Some(from) => {
                        self.expect_to()?;
                        let to = self.expect_ident_like()?;
                        A::RenameConstraint(from, to)
                    }
                    None => {
                        self.expect_to()?;
                        A::RenameTo(self.expect_ident_like()?)
                    }
                }
            }
            other => {
                return Err(self.err(alloc::format!("unsupported ALTER DOMAIN action {other:?}")));
            }
        };
        Ok(Statement::AlterDomain { name, action })
    }

    /// `CONSTRAINT <name>`, when it is next.
    fn constraint_name(&mut self) -> Result<Option<String>, ParseError> {
        if !self.domain_word("constraint") {
            return Ok(None);
        }
        self.advance();
        self.expect_ident_like().map(Some)
    }

    /// After `ADD [CONSTRAINT n]`: `NOT NULL`, or `CHECK (…) [NOT VALID]`.
    fn domain_constraint_added(&mut self, name: Option<String>) -> Result<A, ParseError> {
        if matches!(self.peek(), Token::Not) {
            self.not_null()?;
            return Ok(A::AddNotNull(name));
        }
        if !self.domain_word("check") {
            return Err(self.err(alloc::format!(
                "ALTER DOMAIN ADD expects CHECK or NOT NULL, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err("expected '(' after CHECK".into()));
        }
        self.advance();
        let check = self.parse_expr(0)?;
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err("expected ')' after CHECK expression".into()));
        }
        self.advance();
        let not_valid = matches!(self.peek(), Token::Not)
            && matches!(self.tokens.get(self.pos + 1), Some(Token::Ident(w)) if w.eq_ignore_ascii_case("valid"));
        if not_valid {
            self.advance();
            self.advance();
        }
        Ok(A::AddConstraint {
            name,
            check,
            not_valid,
        })
    }

    /// After `DROP`: `CONSTRAINT [IF EXISTS] n`, `DEFAULT` or `NOT NULL`.
    fn domain_dropped(&mut self) -> Result<A, ParseError> {
        match self.peek() {
            Token::Ident(s) if s.eq_ignore_ascii_case("constraint") => {
                self.advance();
                let if_exists = self.domain_word("if");
                if if_exists {
                    self.advance();
                    self.expect_domain_word("exists")?;
                }
                let name = self.expect_ident_like()?;
                Ok(A::DropConstraint { name, if_exists })
            }
            Token::Default => {
                self.advance();
                Ok(A::DropDefault)
            }
            Token::Not => {
                self.not_null()?;
                Ok(A::DropNotNull)
            }
            other => Err(self.err(alloc::format!(
                "ALTER DOMAIN DROP expects CONSTRAINT / DEFAULT / NOT NULL, got {other:?}"
            ))),
        }
    }

    fn domain_word(&self, word: &str) -> bool {
        matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case(word))
    }

    fn expect_domain_word(&mut self, word: &str) -> Result<(), ParseError> {
        if !self.domain_word(word) {
            return Err(self.err(alloc::format!(
                "expected {}, got {:?}",
                word.to_ascii_uppercase(),
                self.peek()
            )));
        }
        self.advance();
        Ok(())
    }

    fn expect_to(&mut self) -> Result<(), ParseError> {
        if !matches!(self.peek(), Token::To) {
            return Err(self.err("expected TO after RENAME".into()));
        }
        self.advance();
        Ok(())
    }

    /// `NOT NULL`, NOT next.
    pub(super) fn not_null(&mut self) -> Result<(), ParseError> {
        self.advance();
        if !matches!(self.peek(), Token::Null) {
            return Err(self.err("expected NULL after NOT".into()));
        }
        self.advance();
        Ok(())
    }
}
