//! `CREATE DATABASE name [WITH] [option [=] value …]`: SPG keeps the name,
//! the collation, the template name and the owner; the other options have nothing to act on.
//! And `DROP DATABASE`'s options.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::Statement;
use crate::lexer::Token;

impl Parser {
    /// At `DATABASE`, after `CREATE`.
    pub(super) fn parse_create_database(&mut self) -> Result<Statement, ParseError> {
        let name = self.scan_database_name();
        let (collation, template, owner) = self.scan_database_options()?;
        Ok(Statement::NoOpPreventedInTransaction {
            what: String::from("CREATE DATABASE"),
            collation,
            template,
            name,
            owner,
        })
    }

    /// v7.38.19 — the database name a `CREATE DATABASE` names, skipping
    /// an `IF NOT EXISTS`. Consumes only the name; the collation scanner
    /// runs after it and eats the rest.
    fn scan_database_name(&mut self) -> Option<String> {
        // The caller has only PEEKED at `DATABASE`; step past it, or the
        // first identifier found is the keyword itself. It was, and
        // `pg_database` listed a database called `database`.
        if matches!(self.peek(), Token::Ident(w) | Token::QuotedIdent(w) if w.eq_ignore_ascii_case("database"))
        {
            self.advance();
        }
        for kw in ["if", "not", "exists"] {
            if matches!(self.peek(), Token::Ident(w) | Token::QuotedIdent(w) if w.eq_ignore_ascii_case(kw))
            {
                self.advance();
            }
        }
        match self.peek().clone() {
            Token::Ident(w) | Token::QuotedIdent(w) => {
                self.advance();
                Some(w)
            }
            _ => None,
        }
    }

    /// v7.38.18 — consume to the statement boundary like
    /// `consume_until_statement_boundary`, but pick out the collation a
    /// `CREATE DATABASE` asked for on the way, and its owner.
    ///
    /// `LC_COLLATE 'de_DE.utf8'` and `LOCALE 'de_DE.utf8'` both count;
    /// `LC_CTYPE` does not, because SPG has no separate ctype and
    /// pretending to honour it would be the more misleading answer. An
    /// `=` between the keyword and the value is optional, as in PG.
    ///
    /// The whole statement used to be thrown away. Being single-database
    /// makes the NAME a no-op; it does not make the collation one.
    fn scan_database_options(
        &mut self,
    ) -> Result<(Option<String>, Option<String>, Option<String>), ParseError> {
        let mut want_value = false;
        let mut found: Option<String> = None;
        let mut owner = None;
        let mut template = None;
        loop {
            let tok = self.peek().clone();
            match &tok {
                Token::Semicolon | Token::Eof => break,
                Token::Ident(w) | Token::QuotedIdent(w) if w.eq_ignore_ascii_case("owner") => {
                    self.advance();
                    if matches!(self.peek(), Token::Eq) {
                        self.advance();
                    }
                    owner = self.database_owner()?;
                    continue;
                }
                Token::Ident(w) | Token::QuotedIdent(w) if w.eq_ignore_ascii_case("template") => {
                    self.advance();
                    if matches!(self.peek(), Token::Eq) {
                        self.advance();
                    }
                    if let Token::Ident(w) | Token::QuotedIdent(w) | Token::String(w) = self.peek()
                    {
                        template = Some(w.clone());
                        self.advance();
                    }
                    want_value = false;
                    continue;
                }
                Token::Ident(w) | Token::QuotedIdent(w)
                    if w.eq_ignore_ascii_case("lc_collate") || w.eq_ignore_ascii_case("locale") =>
                {
                    want_value = true;
                }
                Token::Eq if want_value => {}
                Token::String(v) if want_value => {
                    found = Some(v.clone());
                    want_value = false;
                }
                Token::Ident(v) | Token::QuotedIdent(v) if want_value => {
                    found = Some(v.clone());
                    want_value = false;
                }
                _ => want_value = false,
            }
            self.advance();
        }
        Ok((found, template, owner))
    }

    /// The role after `OWNER [=]`; `None` for `DEFAULT`, the role running it.
    fn database_owner(&mut self) -> Result<Option<String>, ParseError> {
        match self.peek() {
            Token::Default => {
                self.advance();
                return Ok(None);
            }
            // PostgreSQL's grammar takes a plain name here, not a role spec
            Token::Ident(w)
                if ["current_user", "current_role", "session_user", "user"]
                    .iter()
                    .any(|k| w.eq_ignore_ascii_case(k)) =>
            {
                return Err(self.err(alloc::format!("unexpected token {:?}", self.peek())));
            }
            _ => {}
        }
        self.parse_existing_role_name().map(Some)
    }

    /// After `DROP DATABASE name`: `[WITH] (FORCE [, …])`, FORCE being
    /// PostgreSQL's one option; whether it was given.
    pub(super) fn parse_drop_database_force(&mut self) -> Result<bool, ParseError> {
        let word = |t: &Token, w: &str| matches!(t, Token::Ident(s) if s.eq_ignore_ascii_case(w));
        if word(self.peek(), "with") {
            self.advance();
            if !matches!(self.peek(), Token::LParen) {
                return Err(self.err(alloc::format!("unexpected token {:?}", self.peek())));
            }
        }
        if !matches!(self.peek(), Token::LParen) {
            return Ok(false);
        }
        self.advance();
        loop {
            if !word(self.peek(), "force") {
                return Err(self.err(alloc::format!("unexpected token {:?}", self.peek())));
            }
            self.advance();
            match self.peek() {
                Token::Comma => {
                    self.advance();
                }
                Token::RParen => {
                    self.advance();
                    return Ok(true);
                }
                t => return Err(self.err(alloc::format!("unexpected token {t:?}"))),
            }
        }
    }
}
