//! The function a FROM item is written as calling, kept on the item
//! whatever the parser rewrites it to, so EXPLAIN can name it as
//! PostgreSQL does; `ROWS FROM (f(…), …)` is written as calling `f`.

use super::{ParseError, Parser};
use crate::ast::TableRef;
use crate::lexer::Token;

impl Parser {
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
