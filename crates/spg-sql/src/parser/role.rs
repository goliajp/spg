//! The tail of `ALTER ROLE|USER <name> …` (the non-SET forms).

use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::{Statement, ValidateOnlyKind};
use crate::lexer::Token;

impl Parser {
    pub(super) fn parse_alter_role_tail(&mut self, name: String) -> Result<Statement, ParseError> {
        // v7.39 (round 750) — PASSWORD in the tail rotates the
        // credential (it was dropped, so the old one kept working);
        // `PASSWORD NULL` clears it. RENAME TO renames the role.
        let mut password: Option<Option<String>> = None;
        let (mut login, mut inherit, mut superuser) = (None, None, None);
        loop {
            let attr = match self.peek() {
                Token::Ident(w) => match w.to_ascii_lowercase().as_str() {
                    "login" | "nologin" => Some((&mut login, w.len() == 5)),
                    "inherit" | "noinherit" => Some((&mut inherit, w.len() == 7)),
                    "superuser" | "nosuperuser" => Some((&mut superuser, w.len() == 9)),
                    _ => None,
                },
                _ => None,
            };
            if let Some((slot, on)) = attr {
                *slot = Some(on);
                self.advance();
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
                    let new_name = self.expect_ident_or_string()?;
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
        if login.is_some() || inherit.is_some() || superuser.is_some() {
            return Ok(Statement::AlterRoleAttributes {
                name,
                login,
                inherit,
                superuser,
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
}
