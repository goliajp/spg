//! The tail of `ALTER ROLE|USER <name> …` (the non-SET forms).

use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::{RoleAttrs, Statement, ValidateOnlyKind};
use crate::lexer::Token;

impl Parser {
    /// One role attribute into `attrs`; `false` when the next token is not
    /// one. A second mention of an attribute is PG's 42601.
    pub(super) fn parse_role_attr(&mut self, attrs: &mut RoleAttrs) -> Result<bool, ParseError> {
        let at = self.pos;
        let redundant = |p: &Self| p.err_at(at, String::from("conflicting or redundant options"));
        match self.peek().clone() {
            Token::Connection => {
                self.advance();
                if !matches!(self.advance(), Token::Limit) {
                    return Err(self.err(String::from("expected LIMIT after CONNECTION")));
                }
                let n_at = self.pos;
                let n = i32::try_from(self.expect_signed_int()?).map_err(|_| {
                    self.err_at(n_at, String::from("expected a 32-bit connection limit"))
                })?;
                if attrs.conn_limit.replace(n).is_some() {
                    return Err(redundant(self));
                }
            }
            Token::Ident(w) if w.eq_ignore_ascii_case("valid") => {
                self.advance();
                self.expect_keyword_ident("until")?;
                let t = self.expect_string_literal()?;
                if attrs.valid_until.replace(t).is_some() {
                    return Err(redundant(self));
                }
            }
            Token::Ident(w) => {
                let Some((slot, on)) = attrs.flag(&w) else {
                    return Ok(false);
                };
                if slot.replace(on).is_some() {
                    return Err(redundant(self));
                }
                self.advance();
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn parse_alter_role_tail(&mut self, name: String) -> Result<Statement, ParseError> {
        // v7.39 (round 750) — PASSWORD in the tail rotates the
        // credential (it was dropped, so the old one kept working);
        // `PASSWORD NULL` clears it. RENAME TO renames the role.
        let mut password: Option<Option<String>> = None;
        let mut attrs = RoleAttrs::default();
        loop {
            if self.parse_role_attr(&mut attrs)? {
                continue;
            }
            match self.peek() {
                Token::Semicolon | Token::Eof => break,
                Token::Ident(w) if w.eq_ignore_ascii_case("rename") => {
                    self.advance();
                    if matches!(self.peek(), Token::To) {
                        self.advance();
                    } else {
                        self.expect_keyword_ident("to")?;
                    }
                    let new_name = self.parse_new_role_name()?;
                    return Ok(Statement::AlterRoleRename { name, new_name });
                }
                Token::Ident(w) if w.eq_ignore_ascii_case("password") => {
                    self.advance();
                    match self.advance() {
                        Token::String(p) => password = Some(Some(p)),
                        Token::Null => password = Some(None),
                        Token::Ident(n) if n.eq_ignore_ascii_case("null") => {
                            password = Some(None);
                        }
                        other => {
                            return Err(self.err(alloc::format!(
                                "expected password string or NULL after PASSWORD, got {other:?}"
                            )));
                        }
                    }
                }
                _ => {
                    self.advance();
                }
            }
        }
        if name.eq_ignore_ascii_case("all") {
            // `ALTER ROLE ALL …` names every role; nothing to check.
            return Ok(Statement::Empty);
        }
        if !attrs.is_empty() {
            return Ok(Statement::AlterRoleAttributes {
                name,
                attrs,
                password,
            });
        }
        if let Some(pw) = password {
            return Ok(Statement::AlterRolePassword { name, password: pw });
        }
        Ok(Statement::ValidateOnly {
            kind: ValidateOnlyKind::RoleName,
            names: alloc::vec![name],
        })
    }

    /// The name of a role being made or renamed. `none` and `public` are
    /// reserved, and the unquoted CURRENT_USER family is not a name here; a
    /// string is a MySQL account name and is taken as written.
    pub(super) fn parse_new_role_name(&mut self) -> Result<String, ParseError> {
        let at = self.pos;
        if let Token::Ident(w) = self.peek() {
            if matches!(w.as_str(), "current_user" | "current_role" | "session_user") {
                let msg = alloc::format!(
                    "{} cannot be used as a role name here",
                    w.to_ascii_uppercase()
                );
                return Err(self.err_at(at, msg));
            }
        }
        let ident = !matches!(self.peek(), Token::String(_));
        let name = self.expect_ident_or_string()?;
        if ident && !self.mysql_dialect && (name == "none" || name == "public") {
            return Err(self.err_at(at, reserved(&name)));
        }
        Ok(name)
    }

    /// The name of a role that should exist. `none` is reserved; `public` is
    /// left for the caller to find missing.
    pub(super) fn parse_existing_role_name(&mut self) -> Result<String, ParseError> {
        let at = self.pos;
        let ident = !matches!(self.peek(), Token::String(_));
        let name = self.expect_ident_or_string()?;
        if ident {
            self.refuse_none(at, &name)?;
        }
        Ok(name)
    }

    /// `role [, …]` where each names a role, as a policy's TO list does.
    pub(super) fn parse_role_name_list(&mut self) -> Result<alloc::vec::Vec<String>, ParseError> {
        let mut out = alloc::vec::Vec::new();
        loop {
            let at = self.pos;
            let name = self.expect_ident_like()?;
            self.refuse_none(at, &name)?;
            out.push(name);
            if !matches!(self.peek(), Token::Comma) {
                return Ok(out);
            }
            self.advance();
        }
    }

    fn refuse_none(&self, at: usize, name: &str) -> Result<(), ParseError> {
        if name == "none" && !self.mysql_dialect {
            return Err(self.err_at(at, reserved(name)));
        }
        Ok(())
    }
}

pub(super) fn reserved(name: &str) -> String {
    alloc::format!("role name \"{name}\" is reserved")
}
