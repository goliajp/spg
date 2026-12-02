//! The column, or part of one, an assignment in a SET list names.

use alloc::format;

use super::super::{ParseError, Parser};
use super::{Part, Place, SetTarget};
use crate::ast::{Expr, Literal};
use crate::lexer::Token;
use crate::namespace::bare_of;

impl Parser {
    /// `c`, `c.f`, `c[i]`, `c[i:j]` or `c[i].f`. Under MySQL the first of
    /// two names is the column's table.
    pub(super) fn parse_place(&mut self, target: &SetTarget<'_>) -> Result<Place, ParseError> {
        let at = self.pos;
        let next = (self.peek(), self.tokens.get(at + 1));
        let name = |t: Option<&Token>| match t {
            Some(Token::Ident(s) | Token::QuotedIdent(s)) => Some(s.clone()),
            _ => None,
        };
        let first = name(Some(next.0)).filter(|_| matches!(next.1, Some(Token::Dot)));
        let mysql = self.mysql_dialect;
        // MySQL tells the case of a table's name and an alias apart
        let same = |a: &str, b: &str| {
            if mysql {
                a == b
            } else {
                a.eq_ignore_ascii_case(b)
            }
        };
        let known =
            |q: &str| same(q, bare_of(target.table)) || target.alias.is_some_and(|a| same(a, q));
        let qualifies = target.joined || mysql && first.is_some();
        // `expect_ident_like` reads a qualified name as its last part
        let col = match first.clone().filter(|_| !qualifies) {
            Some(col) => {
                self.advance();
                col
            }
            None => self.expect_ident_like()?,
        };
        let col = match first.as_ref().filter(|_| mysql && !target.joined) {
            // MySQL's unknown column, named as written
            Some(q) if !known(q) => format!("{q}.{col}"),
            _ => col,
        };
        // one naming a source table would update two tables
        if let Some(q) = first.as_ref().filter(|_| target.joined)
            && !known(q)
        {
            return Err(self.err(format!(
                "multi-table UPDATE can only assign to its first table ({}); \
                 `{q}.{col}` targets another table",
                target.table
            )));
        }
        let part = match self.peek() {
            Token::LBracket => self.parse_element()?,
            Token::Dot if !qualifies => {
                self.advance();
                Part::Field(self.expect_ident_like()?)
            }
            _ => Part::Whole,
        };
        Ok(Place { at, col, part })
    }

    /// `[i]`, `[i:j]` or `[i].f` after a column's name.
    fn parse_element(&mut self) -> Result<Part, ParseError> {
        self.advance();
        let index = self.parse_expr(0)?;
        let mut to = None;
        if matches!(self.peek(), Token::Colon) {
            self.advance();
            to = Some(if matches!(self.peek(), Token::RBracket) {
                Expr::Literal(Literal::Null)
            } else {
                self.parse_expr(0)?
            });
        }
        if !matches!(self.peek(), Token::RBracket) {
            return Err(self.err(format!(
                "expected ']' after an array subscript in a SET list, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let field = self.subscript_field_target();
        Ok(Part::Element((index, to, field).into()))
    }
}
