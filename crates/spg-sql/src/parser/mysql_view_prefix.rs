//! MySQL's view prefix clauses, between `CREATE [OR REPLACE]` (or `ALTER`)
//! and `VIEW`, in any order:
//!
//! * `ALGORITHM = {UNDEFINED|MERGE|TEMPTABLE}`
//! * `DEFINER = <user>` (a quoted string, a bare name, or `name@host`)
//! * `SQL SECURITY {DEFINER|INVOKER}`
//!
//! The algorithm is a planner hint SPG does not need, and a view is its
//! maker's whatever its definer says. `SQL SECURITY` decides whose
//! privileges the view reads with, so it becomes the view's
//! `security_invoker` option. `TRIGGER` takes a definer alone.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::Statement;
use crate::lexer::Token;
use crate::mysql_trigger::Definer;

/// What the prefix clauses say.
#[derive(Default)]
pub(super) struct ViewPrefix {
    /// `SQL SECURITY INVOKER`, or `false` for `DEFINER`.
    pub(super) security: Option<bool>,
    /// An algorithm is written.
    algorithm: bool,
    /// The definer; `None` when not written, or `CURRENT_USER`.
    definer: Option<Definer>,
}

impl Parser {
    /// Whether the word `s` opens a prefix clause.
    pub(super) fn starts_mysql_view_prefix(s: &str) -> bool {
        ["algorithm", "definer", "sql"]
            .iter()
            .any(|w| s.eq_ignore_ascii_case(w))
    }

    /// At a prefix clause after `CREATE [OR REPLACE]`: the clauses, `VIEW`,
    /// then the view; or `DEFINER = user TRIGGER` and the trigger.
    pub(super) fn parse_mysql_prefixed_view(
        &mut self,
        or_replace: bool,
    ) -> Result<Statement, ParseError> {
        let prefix = self.consume_mysql_view_prefix()?;
        let next = self.peek().clone();
        let for_trigger = !or_replace && prefix.security.is_none() && !prefix.algorithm;
        if for_trigger && self.at_word("trigger") {
            self.advance();
            let mut made = self.parse_create_trigger_after_keyword(false)?;
            if let Statement::CreateTrigger(t) = &mut made
                && let Some(body) = &mut t.mysql_body
            {
                body.definer = prefix.definer;
            }
            return Ok(made);
        }
        if !matches!(&next, Token::Ident(s) | Token::QuotedIdent(s) if s.eq_ignore_ascii_case("view"))
        {
            return Err(self.err(alloc::format!(
                "expected VIEW after MySQL view prefix (ALGORITHM/DEFINER/SQL SECURITY), got {next:?}"
            )));
        }
        self.advance();
        let view = self.parse_create_view_after_keyword(or_replace, false, false)?;
        Ok(with_security(view, prefix.security))
    }

    /// The prefix clauses.
    /// Stops at the first token that starts no clause (the caller then
    /// expects `VIEW`).
    pub(super) fn consume_mysql_view_prefix(&mut self) -> Result<ViewPrefix, ParseError> {
        let mut prefix = ViewPrefix::default();
        loop {
            match self.peek().clone() {
                Token::Ident(s) | Token::QuotedIdent(s) if s.eq_ignore_ascii_case("algorithm") => {
                    prefix.algorithm = true;
                    self.advance();
                    if matches!(self.peek(), Token::Eq) {
                        self.advance();
                    }
                    // any bare value parses, so a later MySQL's algorithm does not break
                    if matches!(
                        self.peek(),
                        Token::Ident(_) | Token::QuotedIdent(_) | Token::String(_)
                    ) {
                        self.advance();
                    }
                }
                Token::Ident(s) | Token::QuotedIdent(s) if s.eq_ignore_ascii_case("definer") => {
                    self.advance();
                    if matches!(self.peek(), Token::Eq) {
                        self.advance();
                    }
                    prefix.definer = self.mysql_definer();
                }
                Token::Ident(s) | Token::QuotedIdent(s) if s.eq_ignore_ascii_case("sql") => {
                    // a bare `SQL` starts no clause: leave it for the caller to refuse
                    let save = self.pos;
                    self.advance();
                    if !matches!(self.peek(), Token::Ident(s2) | Token::QuotedIdent(s2)
                        if s2.eq_ignore_ascii_case("security"))
                    {
                        self.pos = save;
                        return Ok(prefix);
                    }
                    self.advance();
                    prefix.security = match self.peek().clone() {
                        Token::Ident(w) | Token::QuotedIdent(w)
                            if w.eq_ignore_ascii_case("invoker") =>
                        {
                            Some(true)
                        }
                        Token::Ident(w) | Token::QuotedIdent(w)
                            if w.eq_ignore_ascii_case("definer") =>
                        {
                            Some(false)
                        }
                        other => {
                            return Err(self.err(alloc::format!(
                                "expected DEFINER or INVOKER after SQL SECURITY, got {other:?}"
                            )));
                        }
                    };
                    self.advance();
                }
                _ => return Ok(prefix),
            }
        }
    }

    /// `user`, `user@host` or `CURRENT_USER [()]`, which names none.
    fn mysql_definer(&mut self) -> Option<Definer> {
        if self.at_word("current_user") {
            self.advance();
            if matches!(self.peek(), Token::LParen) {
                self.advance();
                if matches!(self.peek(), Token::RParen) {
                    self.advance();
                }
            }
            return None;
        }
        let user = self.mysql_account_word()?;
        let mut host = String::from("%");
        if matches!(self.peek(), Token::At) {
            self.advance();
            host = self.mysql_account_word()?;
        } else if let Token::SessionVar(at_host) = self.peek().clone() {
            self.advance();
            host = String::from(at_host.trim_start_matches('@'));
        }
        Some(Definer { user, host })
    }

    fn mysql_account_word(&mut self) -> Option<String> {
        let (Token::String(s) | Token::Ident(s) | Token::QuotedIdent(s)) = self.peek().clone()
        else {
            return None;
        };
        self.advance();
        Some(s)
    }
}

/// The view `stmt` with a written `SQL SECURITY` kept as its
/// `security_invoker` option.
pub(super) fn with_security(stmt: Statement, security: Option<bool>) -> Statement {
    match (stmt, security) {
        (Statement::CreateView(mut v), Some(invoker)) => {
            let value = if invoker { "true" } else { "false" };
            v.options
                .push((String::from("security_invoker"), String::from(value)));
            Statement::CreateView(v)
        }
        (stmt, _) => stmt,
    }
}
