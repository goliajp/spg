//! PL/pgSQL's FOREACH loop over an array.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::PlPgSqlStmtKind;
use crate::lexer::Token;

impl Parser {
    /// `FOREACH <var> [SLICE n] IN ARRAY <expr> LOOP … END LOOP`, `FOREACH`
    /// consumed
    pub(super) fn parse_plpgsql_foreach(
        &mut self,
        label: Option<String>,
    ) -> Result<PlPgSqlStmtKind, ParseError> {
        let at =
            |p: &Self, w: &str| matches!(p.peek(), Token::Ident(s) if s.eq_ignore_ascii_case(w));
        // one variable, or a list each element's fields go to in turn
        let mut var = alloc::string::String::new();
        loop {
            match self.advance() {
                Token::Ident(s) | Token::QuotedIdent(s) => var.push_str(&s),
                other => return Err(self.err(alloc::format!("syntax error at or near {other:?}"))),
            }
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
            var.push(',');
        }
        let mut slice = 0;
        if at(self, "slice") {
            self.advance();
            slice = match self.advance() {
                Token::Integer(n) => u32::try_from(n).unwrap_or(u32::MAX),
                other => return Err(self.err(alloc::format!("syntax error at or near {other:?}"))),
            };
        }
        if !matches!(self.peek(), Token::In) {
            return Err(self.err(alloc::format!("syntax error at or near {:?}", self.peek())));
        }
        self.advance();
        if !at(self, "array") {
            return Err(self.err(alloc::format!("syntax error at or near {:?}", self.peek())));
        }
        self.advance();
        let array = self.parse_expr(0)?;
        if !at(self, "loop") {
            return Err(self.err(alloc::format!("syntax error at or near {:?}", self.peek())));
        }
        self.advance();
        let body = self.parse_plpgsql_stmt_list_until_end()?;
        self.expect_end_loop(label.as_deref(), "FOREACH")?;
        Ok(PlPgSqlStmtKind::ForEach {
            var,
            slice,
            array,
            body,
            label,
        })
    }
}
