//! The function a FROM item is written as calling, kept on the item
//! whatever the parser rewrites it to, so EXPLAIN can name it as
//! PostgreSQL does; `ROWS FROM (f(…), …)` is written as calling `f`.

use super::{ParseError, Parser};
use crate::ast::TableRef;
use crate::lexer::Token;

impl Parser {
    /// `pg_catalog.` before a call in FROM, quoted or not, is stepped over, so
    /// every table function is told by its bare name. It stays before a quoted
    /// name with a capital in it, which names no built-in, and a user schema
    /// always does.
    pub(super) fn skip_catalog_of_call(&mut self) {
        let at = |i: usize| self.tokens.get(self.pos + i);
        let catalog = match at(0) {
            Some(Token::Ident(s)) => s.eq_ignore_ascii_case("pg_catalog"),
            Some(Token::QuotedIdent(s)) => s == "pg_catalog",
            _ => false,
        };
        let builtin = match at(2) {
            Some(Token::Ident(_)) => true,
            Some(Token::QuotedIdent(f)) => !f.contains(|c: char| c.is_ascii_uppercase()),
            _ => false,
        };
        let called = matches!((at(1), at(3)), (Some(Token::Dot), Some(Token::LParen)));
        if catalog && builtin && called {
            self.advance();
            self.advance();
            // behind a schema it is a name like any other
            if self.at_bare_position() {
                self.tokens[self.pos] = Token::QuotedIdent("position".into());
            }
        }
    }

    pub(super) fn parse_table_ref(&mut self) -> Result<TableRef, ParseError> {
        let at = |i: usize| self.tokens.get(self.pos + i);
        let word = |t: Option<&Token>| match t {
            Some(Token::Ident(s) | Token::QuotedIdent(s)) => Some(s.to_ascii_lowercase()),
            _ => None,
        };
        let skip = usize::from(word(at(0)).as_deref() == Some("lateral"));
        let skip = if matches!(at(skip + 1), Some(Token::Dot)) {
            skip + 2
        } else {
            skip
        };
        // `ROWS FROM (f(…), …)` is written as calling its first function
        let rows_from = word(at(skip)).as_deref() == Some("rows")
            && matches!(at(skip + 1), Some(Token::From))
            && matches!(at(skip + 2), Some(Token::LParen));
        let skip = if rows_from { skip + 3 } else { skip };
        let written =
            word(at(skip)).filter(|w| w != "rows" && matches!(at(skip + 1), Some(Token::LParen)));
        let mut t = self.parse_table_ref_body()?;
        if !t.names_a_relation() {
            t.written_function = written;
        }
        Ok(t)
    }
}
