//! The value an EXPLAIN option takes, and the legacy `EXPLAIN VERBOSE`.

use super::Parser;
use crate::lexer::Token;

impl Parser {
    /// An option's optional boolean (`ON`, `OFF`, `TRUE`, `FALSE`, `1`,
    /// `0`); bare, it is on.
    pub(super) fn explain_flag(&mut self) -> bool {
        let value = match self.peek() {
            Token::On | Token::True => true,
            Token::False => false,
            Token::Ident(v) | Token::QuotedIdent(v) if v.eq_ignore_ascii_case("true") => true,
            Token::Ident(v) | Token::QuotedIdent(v)
                if v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("false") =>
            {
                false
            }
            Token::Integer(n) if *n == 0 || *n == 1 => *n == 1,
            _ => return true,
        };
        self.advance();
        value
    }

    /// `VERBOSE` after `EXPLAIN [ANALYZE]`, the form without parentheses.
    pub(super) fn explain_verbose_word(&mut self) -> bool {
        let verbose = matches!(self.peek(), Token::Ident(w) | Token::QuotedIdent(w) if w.eq_ignore_ascii_case("verbose"));
        if verbose {
            self.advance();
        }
        verbose
    }
}
