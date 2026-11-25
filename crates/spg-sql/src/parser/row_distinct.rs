//! `(a, b) IS [NOT] DISTINCT FROM (c, d)`, which PostgreSQL 18.6 reads as
//! one comparison per pair: any pair distinct, or every pair not.

use alloc::string::ToString;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{BinOp, Expr};
use crate::lexer::Token;

impl Parser {
    /// Whether a row constructor or a parenthesized subquery follows the
    /// operator at the cursor; any other operand is read as an expression's.
    pub(super) fn row_follows(&self) -> bool {
        let at = |n: usize| self.tokens.get(self.pos + n);
        matches!(at(1), Some(Token::LParen))
            || (matches!(at(1), Some(Token::Ident(s)) if s.eq_ignore_ascii_case("row"))
                && matches!(at(2), Some(Token::LParen)))
    }

    /// The rest of `row IS [NOT] DISTINCT FROM …`, at `DISTINCT`.
    pub(super) fn parse_row_distinct(
        &mut self,
        row: Vec<Expr>,
        negated: bool,
    ) -> Result<Expr, ParseError> {
        self.advance(); // DISTINCT
        if !matches!(self.peek(), Token::From) {
            return Err(self.err(alloc::format!(
                "expected FROM after IS DISTINCT, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("row"))
            && matches!(self.tokens.get(self.pos + 1), Some(Token::LParen))
        {
            self.advance();
        }
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err(alloc::format!(
                "expected a row after IS DISTINCT FROM, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let mut rhs = alloc::vec![self.parse_row_item()?];
        while matches!(self.peek(), Token::Comma) {
            self.advance();
            rhs.push(self.parse_row_item()?);
        }
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(alloc::format!(
                "expected ')' after right-hand row, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        if rhs.len() != row.len() {
            return Err(self.err("unequal number of entries in row expressions".to_string()));
        }
        let op = if negated {
            BinOp::IsNotDistinctFrom
        } else {
            BinOp::IsDistinctFrom
        };
        Ok(crate::ast::row_comparison(&row, op, &rhs).expect("rows of one length"))
    }
}
