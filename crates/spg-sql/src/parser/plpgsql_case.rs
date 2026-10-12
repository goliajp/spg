//! PL/pgSQL's CASE statement.

use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::PlPgSqlStmtKind;
use crate::lexer::Token;

impl Parser {
    /// `CASE [x] WHEN a, b THEN … [ELSE …] END CASE`, `CASE` consumed
    pub(super) fn parse_plpgsql_case(&mut self) -> Result<PlPgSqlStmtKind, ParseError> {
        let at =
            |p: &Self, w: &str| matches!(p.peek(), Token::Ident(s) if s.eq_ignore_ascii_case(w));
        let selector = if at(self, "when") {
            None
        } else {
            Some(self.parse_expr(0)?)
        };
        let mut branches = Vec::new();
        while at(self, "when") {
            self.advance();
            let mut whens = alloc::vec![self.parse_expr(0)?];
            while matches!(self.peek(), Token::Comma) {
                self.advance();
                whens.push(self.parse_expr(0)?);
            }
            if !at(self, "then") {
                return Err(self.err(alloc::format!("syntax error at or near {:?}", self.peek())));
            }
            self.advance();
            branches.push((whens, self.parse_plpgsql_stmt_list_until_end()?));
        }
        if branches.is_empty() {
            return Err(self.err(alloc::format!("syntax error at or near {:?}", self.peek())));
        }
        let else_branch = if at(self, "else") {
            self.advance();
            Some(self.parse_plpgsql_stmt_list_until_end()?)
        } else {
            None
        };
        for w in ["end", "case"] {
            if !at(self, w) {
                return Err(self.err(alloc::format!("syntax error at or near {:?}", self.peek())));
            }
            self.advance();
        }
        Ok(PlPgSqlStmtKind::Case {
            selector,
            branches,
            else_branch,
        })
    }
}
