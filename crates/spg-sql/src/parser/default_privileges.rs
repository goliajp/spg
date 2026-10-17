//! `ALTER DEFAULT PRIVILEGES`, and the privilege list it shares with
//! `GRANT` / `REVOKE`.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{AlterDefaultPrivilegesStatement, DefaultPrivObjects, GrantPriv, Statement};
use crate::lexer::Token;

impl Parser {
    /// The privilege list: `ALL [PRIVILEGES] [(cols)]` (an empty list), or
    /// comma-separated words each with an optional COLUMN list.
    pub(super) fn parse_privilege_list(&mut self) -> Result<Vec<GrantPriv>, ParseError> {
        let mut privileges: Vec<GrantPriv> = Vec::new();
        if matches!(self.peek(), Token::All) {
            self.advance();
            if self.peek_keyword_ident("privileges") {
                self.advance();
            }
            // `GRANT ALL (col) ON t TO r` — every column privilege, on that
            // column only.
            if matches!(self.peek(), Token::LParen) {
                let columns = self.parse_grant_column_list()?;
                privileges.push(GrantPriv {
                    word: "ALL".into(),
                    columns,
                });
            }
        } else {
            loop {
                // SELECT and INSERT lex as reserved tokens, so they never
                // reach `expect_ident_like` as plain idents; the rest
                // (UPDATE / DELETE / TRUNCATE / REFERENCES / TRIGGER /
                // MAINTAIN) are ordinary identifiers.
                let w = match self.peek() {
                    Token::Select => {
                        self.advance();
                        "SELECT".to_string()
                    }
                    Token::Insert => {
                        self.advance();
                        "INSERT".to_string()
                    }
                    // v7.39 (read01 round 60) — CREATE is a privilege word on a
                    // schema / database, and it lexes as a reserved token.
                    Token::Create => {
                        self.advance();
                        "CREATE".to_string()
                    }
                    // NOT upper-cased: in the no-ON shape (`GRANT devs TO
                    // alice`) these "privilege words" are ROLE NAMES, and a
                    // role name is case-sensitive. `priv_from_word` folds case
                    // itself when they really are privileges.
                    _ => self.expect_ident_like()?,
                };
                // a parameter's two-word privilege
                let w = if w.eq_ignore_ascii_case("alter") && self.peek_keyword_ident("system") {
                    self.advance();
                    "ALTER SYSTEM".to_string()
                } else {
                    w
                };
                // v7.39 (read01 round 59) — the optional per-privilege COLUMN
                // list: `GRANT SELECT (a, b), INSERT (c) ON t TO dan`.
                let columns = if matches!(self.peek(), Token::LParen) {
                    self.parse_grant_column_list()?
                } else {
                    Vec::new()
                };
                privileges.push(GrantPriv { word: w, columns });
                if matches!(self.peek(), Token::Comma) {
                    self.advance();
                } else {
                    break;
                }
            }
        }
        Ok(privileges)
    }

    /// After `ALTER DEFAULT`.
    pub(super) fn parse_alter_default_privileges(&mut self) -> Result<Statement, ParseError> {
        self.expect_keyword_ident("privileges")?;
        let mut roles = Vec::new();
        let mut schemas = Vec::new();
        loop {
            if matches!(self.peek(), Token::For) {
                self.advance();
                if !self.peek_keyword_ident("user") {
                    self.expect_keyword_ident("role")?;
                } else {
                    self.advance();
                }
                roles.extend(self.parse_role_name_list()?);
            } else if matches!(self.peek(), Token::In) {
                self.advance();
                self.expect_keyword_ident("schema")?;
                schemas.extend(self.ident_list()?);
            } else {
                break;
            }
        }
        let grant = match self.peek() {
            Token::Ident(s) if s.eq_ignore_ascii_case("grant") => true,
            Token::Ident(s) if s.eq_ignore_ascii_case("revoke") => false,
            other => {
                return Err(self.err(alloc::format!("expected GRANT or REVOKE, got {other:?}")));
            }
        };
        self.advance();
        let mut grant_option = false;
        if !grant && self.peek_keyword_ident("grant") {
            self.advance();
            self.expect_keyword_ident("option")?;
            if !matches!(self.advance(), Token::For) {
                return Err(self.err(String::from("expected FOR after GRANT OPTION")));
            }
            grant_option = true;
        }
        let privileges = self.parse_privilege_list()?;
        if !matches!(self.peek(), Token::On) {
            return Err(self.err(alloc::format!("expected ON, got {:?}", self.peek())));
        }
        self.advance();
        let word = match self.advance() {
            Token::Tables => String::from("tables"),
            Token::Ident(w) | Token::QuotedIdent(w) => w.to_ascii_lowercase(),
            other => return Err(self.err(alloc::format!("expected an object type, got {other:?}"))),
        };
        let objects = match word.as_str() {
            "tables" => DefaultPrivObjects::Tables,
            "sequences" => DefaultPrivObjects::Sequences,
            "functions" | "routines" => DefaultPrivObjects::Functions,
            "types" => DefaultPrivObjects::Types,
            "schemas" => DefaultPrivObjects::Schemas,
            other => return Err(self.err(alloc::format!("unrecognized object type \"{other}\""))),
        };
        let grantees = self.parse_grantee_list(grant)?;
        if grant && self.peek_keyword_ident("with") {
            self.advance();
            self.expect_keyword_ident("grant")?;
            self.expect_keyword_ident("option")?;
            grant_option = true;
        }
        if self.peek_keyword_ident("cascade") || self.peek_keyword_ident("restrict") {
            self.advance();
        }
        Ok(Statement::AlterDefaultPrivileges(
            AlterDefaultPrivilegesStatement {
                roles,
                schemas,
                grant,
                grant_option,
                privileges,
                objects,
                grantees,
            },
        ))
    }

    fn ident_list(&mut self) -> Result<Vec<String>, ParseError> {
        let mut out = alloc::vec![self.expect_ident_like()?];
        while matches!(self.peek(), Token::Comma) {
            self.advance();
            out.push(self.expect_ident_like()?);
        }
        Ok(out)
    }
}
