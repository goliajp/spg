//! MySQL's view prefix clauses, between `CREATE [OR REPLACE]` (or `ALTER`)
//! and `VIEW`, in any order:
//!
//! * `ALGORITHM = {UNDEFINED|MERGE|TEMPTABLE}`
//! * `DEFINER = <user>` (a quoted string, a bare name, or `name@host`)
//! * `SQL SECURITY {DEFINER|INVOKER}`
//!
//! The algorithm and the definer are planner and account hints SPG does
//! not need. `SQL SECURITY` decides whose privileges the view reads with,
//! so it becomes the view's `security_invoker` option.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::Statement;
use crate::lexer::Token;

impl Parser {
    /// Whether the word `s` opens a prefix clause.
    pub(super) fn starts_mysql_view_prefix(s: &str) -> bool {
        ["algorithm", "definer", "sql"]
            .iter()
            .any(|w| s.eq_ignore_ascii_case(w))
    }

    /// At a prefix clause after `CREATE [OR REPLACE]`: the clauses, `VIEW`,
    /// then the view.
    pub(super) fn parse_mysql_prefixed_view(
        &mut self,
        or_replace: bool,
    ) -> Result<Statement, ParseError> {
        let security = self.consume_mysql_view_prefix()?;
        // mysqldump never puts these clauses before anything but VIEW
        let next = self.peek().clone();
        if !matches!(&next, Token::Ident(s) | Token::QuotedIdent(s) if s.eq_ignore_ascii_case("view"))
        {
            return Err(self.err(alloc::format!(
                "expected VIEW after MySQL view prefix (ALGORITHM/DEFINER/SQL SECURITY), got {next:?}"
            )));
        }
        self.advance();
        let view = self.parse_create_view_after_keyword(or_replace, false, false)?;
        Ok(with_security(view, security))
    }

    /// Absorb the prefix clauses; `Some(true)` for `SQL SECURITY INVOKER`,
    /// `Some(false)` for `SQL SECURITY DEFINER`, `None` when not written.
    /// Stops at the first token that starts no clause (the caller then
    /// expects `VIEW`).
    pub(super) fn consume_mysql_view_prefix(&mut self) -> Result<Option<bool>, ParseError> {
        let mut security = None;
        loop {
            match self.peek().clone() {
                Token::Ident(s) | Token::QuotedIdent(s) if s.eq_ignore_ascii_case("algorithm") => {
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
                    if matches!(
                        self.peek(),
                        Token::String(_) | Token::Ident(_) | Token::QuotedIdent(_)
                    ) {
                        self.advance();
                        if matches!(self.peek(), Token::At) {
                            self.advance();
                            if matches!(
                                self.peek(),
                                Token::Ident(_) | Token::QuotedIdent(_) | Token::String(_)
                            ) {
                                self.advance();
                            }
                        }
                    }
                }
                Token::Ident(s) | Token::QuotedIdent(s) if s.eq_ignore_ascii_case("sql") => {
                    // a bare `SQL` starts no clause: leave it for the caller to refuse
                    let save = self.pos;
                    self.advance();
                    if !matches!(self.peek(), Token::Ident(s2) | Token::QuotedIdent(s2)
                        if s2.eq_ignore_ascii_case("security"))
                    {
                        self.pos = save;
                        return Ok(security);
                    }
                    self.advance();
                    security = match self.peek().clone() {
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
                _ => return Ok(security),
            }
        }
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
