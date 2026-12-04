//! `(S1, E1) OVERLAPS (S2, E2)`: true when the two periods share a time point.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::{CallSyntax, Expr};
use crate::lexer::Token;

impl Parser {
    /// The rest of `(S1, E1) OVERLAPS …`, at `OVERLAPS`.
    pub(super) fn parse_row_overlaps(&mut self, row: &[Expr]) -> Result<Expr, ParseError> {
        if row.len() != 2 {
            return Err(self.err(alloc::format!(
                "OVERLAPS needs (start, end) pairs; left side has {} elements",
                row.len()
            )));
        }
        self.advance();
        if matches!(self.peek(), Token::Ident(k) if k.eq_ignore_ascii_case("row"))
            && matches!(self.tokens.get(self.pos + 1), Some(Token::LParen))
        {
            self.advance();
        }
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err(alloc::format!(
                "expected '(' after OVERLAPS, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let r0 = self.parse_expr(0)?;
        if !matches!(self.peek(), Token::Comma) {
            return Err(self.err(alloc::format!(
                "OVERLAPS needs (start, end) on the right, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let r1 = self.parse_expr(0)?;
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(alloc::format!(
                "expected ')' after OVERLAPS pair, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        // the function form, whose evaluation reads an interval end
        let args = alloc::vec![row[0].clone(), row[1].clone(), r0, r1];
        let (name, syntax) = (String::from("overlaps"), CallSyntax::Written);
        Ok(Expr::FunctionCall { name, args, syntax })
    }
}
