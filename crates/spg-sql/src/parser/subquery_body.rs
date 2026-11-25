//! The subquery of `IN (…)`, `op ANY (…)`, `op ALL (…)` and `row op (…)`:
//! any query, so a VALUES list, `TABLE t` and a WITH query as well as a
//! SELECT, and one in parentheses of its own.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{BinOp, CallSyntax, Expr, SelectItem, SelectStatement, Statement};
use crate::lexer::Token;

impl Parser {
    /// Whether the cursor, after the opening parenthesis, is at a query.
    #[inline(never)]
    pub(super) fn subquery_ahead(&self) -> bool {
        let at = |n: usize| self.tokens.get(self.pos + n);
        let mut open = 0;
        while matches!(at(open), Some(Token::LParen)) {
            open += 1;
        }
        // MySQL's VALUES(col) is a call
        let query = match at(open) {
            Some(Token::Select) => true,
            Some(Token::Values) => {
                !self.mysql_dialect && matches!(at(open + 1), Some(Token::LParen))
            }
            Some(Token::Table) => {
                open == 0 && matches!(at(1), Some(Token::Ident(_) | Token::QuotedIdent(_)))
            }
            Some(Token::Ident(w)) => open == 0 && w.eq_ignore_ascii_case("with"),
            _ => false,
        };
        // `(SELECT 1) + 1` and `(SELECT 1), 2` are expressions
        query && self.closes_as_query(open)
    }

    /// Whether each of the `open` parentheses at the cursor closes where a
    /// query ends or a set operation takes it.
    fn closes_as_query(&self, open: usize) -> bool {
        if open == 0 {
            return true;
        }
        let (mut depth, mut at) = (0_usize, self.pos);
        loop {
            match self.tokens.get(at) {
                Some(Token::LParen) => depth += 1,
                Some(Token::RParen) => {
                    depth -= 1;
                    let level = depth < open;
                    match self.tokens.get(at + 1) {
                        _ if !level => {}
                        Some(Token::RParen) if depth > 0 => {}
                        Some(Token::RParen) => return true,
                        Some(Token::Union) => return true,
                        Some(Token::Ident(w)) => {
                            return w.eq_ignore_ascii_case("intersect")
                                || w.eq_ignore_ascii_case("except");
                        }
                        _ => return false,
                    }
                }
                None | Some(Token::Eof) => return false,
                _ => {}
            }
            at += 1;
        }
    }

    /// A query and the `)` after it.
    #[inline(never)]
    pub(super) fn parse_subquery_body(&mut self) -> Result<SelectStatement, ParseError> {
        let s = if self.peek_is_with_kw() {
            self.advance();
            self.parse_nested_with_select()?
        } else {
            match self.parse_select_stmt()? {
                Statement::Select(s) => s,
                other => {
                    return Err(self.err(alloc::format!("expected a subquery, got {other:?}")));
                }
            }
        };
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(alloc::format!(
                "expected ')' after subquery, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        Ok(s)
    }

    /// A subquery compared with `n` values, refused at the operator when it
    /// has another number of columns; one with a `*` is counted when it runs.
    pub(super) fn subquery_of_width(
        &mut self,
        n: usize,
        operator: usize,
    ) -> Result<SelectStatement, ParseError> {
        let s = self.parse_subquery_body()?;
        let counted = (s.items.iter()).all(|i| match i {
            SelectItem::Expr { expr, .. } => !matches!(
                expr,
                Expr::FunctionCall { name, .. } if name.starts_with("__record_expand")
            ),
            _ => false,
        });
        if counted && s.items.len() != n {
            return Err(self.err_at(operator, crate::ast::subquery_width(s.items.len(), n)));
        }
        Ok(s)
    }

    /// `row op ANY / ALL (SELECT …)`: `= ANY` is `IN`; the rest
    /// compare the row with each the subquery returns.
    pub(super) fn row_quantified(
        row: Vec<Expr>,
        op: BinOp,
        is_any: bool,
        sub: SelectStatement,
    ) -> Expr {
        let subquery = Box::new(sub);
        if matches!((op, is_any), (BinOp::Eq, true)) {
            return Expr::RowInSubquery {
                row,
                subquery,
                negated: false,
            };
        }
        let call = Expr::FunctionCall {
            syntax: CallSyntax::Written,
            name: String::from("row"),
            args: row,
        };
        Expr::AnyAll {
            expr: Box::new(call),
            op,
            array: Box::new(Expr::ScalarSubquery(subquery)),
            is_any,
        }
    }
}
