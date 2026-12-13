//! The end of `COMMIT`, `END`, `ROLLBACK` and `ABORT`.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::Statement;
use crate::lexer::Token;

/// `WORK` or `TRANSACTION`, which change nothing.
pub(super) fn is_work(t: &Token) -> bool {
    matches!(t, Token::Ident(w) if w.eq_ignore_ascii_case("work") || w.eq_ignore_ascii_case("transaction"))
}

impl Parser {
    pub(super) fn prepared_transaction_end_id(&mut self) -> Result<Option<String>, ParseError> {
        if self.mysql_dialect
            || !matches!(self.peek(), Token::Ident(word) if word.eq_ignore_ascii_case("prepared"))
        {
            return Ok(None);
        }
        self.advance();
        if let Token::String(id) = self.peek() {
            let id = id.clone();
            self.advance();
            Ok(Some(id))
        } else {
            Err(self.err("expected a prepared transaction identifier".into()))
        }
    }

    /// `[WORK | TRANSACTION] [AND [NO] CHAIN]`.
    pub(super) fn parse_transaction_end(&mut self, commit: bool) -> Result<Statement, ParseError> {
        if is_work(self.peek()) {
            self.advance();
        }
        let mut chain = false;
        if matches!(self.peek(), Token::And) {
            self.advance();
            chain = !matches!(self.peek(), Token::Ident(w) if w.eq_ignore_ascii_case("no"));
            if !chain {
                self.advance();
            }
            match self.peek() {
                Token::Ident(w) if w.eq_ignore_ascii_case("chain") => {
                    self.advance();
                }
                other => {
                    return Err(self.err(alloc::format!("expected CHAIN, got {other:?}")));
                }
            }
        }
        Ok(match (commit, chain) {
            (true, false) => Statement::Commit,
            (true, true) => Statement::CommitAndChain,
            (false, false) => Statement::Rollback,
            (false, true) => Statement::RollbackAndChain,
        })
    }
}
