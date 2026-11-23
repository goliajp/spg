//! A parenthesised join in FROM, as PostgreSQL's own deparse writes every
//! view over joins (`FROM ((a JOIN b ON …) LEFT JOIN c ON …)`). Nested on
//! the left it is the same join list; nested on the right of an inner or
//! cross join, every join in it inner or cross, it is that list too, the
//! outer ON added to its last join. With an alias it is a derived table.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{
    BinOp, Expr, FromClause, FromJoin, JoinKind, SelectItem, SelectStatement, TableRef,
};
use crate::lexer::Token;

impl Parser {
    /// Whether a `(` here opens a joined table rather than a subquery.
    pub(super) fn at_joined_table(&self) -> bool {
        matches!(self.peek(), Token::LParen) && self.joined_inside(self.pos + 1)
    }

    /// Whether what starts at `at`, just inside a `(`, is a joined table: a
    /// query is not, nor is a parenthesised item alone (`((SELECT 1))`).
    fn joined_inside(&self, at: usize) -> bool {
        match self.tokens.get(at) {
            Some(Token::LParen) => {
                let close = self.matching_paren(at);
                match close.and_then(|c| self.tokens.get(c + 1)) {
                    Some(Token::RParen) => self.joined_inside(at + 1),
                    // a set operation or a query's tail: the parentheses hold a query
                    Some(
                        Token::Union | Token::Except | Token::Order | Token::Limit | Token::Offset,
                    ) => false,
                    Some(Token::Ident(s))
                        if s.eq_ignore_ascii_case("intersect")
                            || s.eq_ignore_ascii_case("fetch") =>
                    {
                        false
                    }
                    Some(_) => true,
                    None => false,
                }
            }
            Some(Token::Select | Token::Values | Token::Table | Token::RParen) | None => false,
            Some(Token::Ident(s)) => !s.eq_ignore_ascii_case("with"),
            Some(_) => true,
        }
    }

    /// The `)` that closes the `(` at `open`.
    fn matching_paren(&self, open: usize) -> Option<usize> {
        let mut depth = 0usize;
        for (i, t) in self.tokens.iter().enumerate().skip(open) {
            match t {
                Token::LParen => depth += 1,
                Token::RParen => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                Token::Eof => return None,
                _ => {}
            }
        }
        None
    }

    /// `( <from clause> ) [alias]`: the inner clause, or a derived table of
    /// it when it has an alias.
    pub(super) fn parse_joined_table(
        &mut self,
    ) -> Result<Result<FromClause, TableRef>, ParseError> {
        self.advance(); // (
        let inner = self.parse_from_clause()?;
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(alloc::format!(
                "expected ')' after a parenthesised join, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let (alias, columns) = self.parse_optional_alias_with_columns()?;
        let Some(alias) = alias else {
            return Ok(Ok(inner));
        };
        let body = SelectStatement {
            items: alloc::vec![SelectItem::Wildcard],
            from: Some(inner),
            ..Default::default()
        };
        Ok(Err(TableRef {
            name: alias.clone(),
            alias: Some(alias),
            unnest_column_aliases: columns,
            lateral_subquery: Some(Box::new(body)),
            ..Default::default()
        }))
    }

    /// The first FROM item, and the joins a parenthesised join there brings.
    pub(super) fn parse_first_from_item(
        &mut self,
    ) -> Result<(TableRef, Vec<FromJoin>), ParseError> {
        if !self.at_joined_table() {
            return Ok((self.parse_table_ref()?, Vec::new()));
        }
        Ok(match self.parse_joined_table()? {
            Ok(inner) => (inner.primary, inner.joins),
            Err(derived) => (derived, Vec::new()),
        })
    }

    /// The table a `kind` join takes; `None` where a parenthesised join
    /// there added its joins to `joins` itself.
    pub(super) fn parse_join_right(
        &mut self,
        kind: JoinKind,
        natural: bool,
        joins: &mut Vec<FromJoin>,
    ) -> Result<Option<TableRef>, ParseError> {
        if !self.at_joined_table() {
            return self.parse_table_ref().map(Some);
        }
        match self.parse_joined_table()? {
            Err(derived) => Ok(Some(derived)),
            Ok(_) if natural => Err(self.err(String::from(
                "a parenthesised join after NATURAL is not supported",
            ))),
            Ok(inner) if flattens(kind, &inner) => {
                joins.extend(self.nested_right_joins(kind, inner)?);
                Ok(None)
            }
            Ok(inner) => self.nested_join_table(inner).map(Some),
        }
    }

    /// A parenthesised join that does not flatten into the join list: a
    /// derived table the engine names the columns of.
    fn nested_join_table(&mut self, inner: FromClause) -> Result<TableRef, ParseError> {
        let name = alloc::format!("__spg_nested_join_{}", self.pos);
        let body = SelectStatement {
            items: alloc::vec![SelectItem::Wildcard],
            from: Some(inner),
            ..Default::default()
        };
        Ok(TableRef {
            name: name.clone(),
            alias: Some(name),
            lateral_subquery: Some(Box::new(body)),
            nested_join: true,
            ..Default::default()
        })
    }

    /// The joins a parenthesised join on the right of `kind` adds, its ON
    /// read here and joined to the last of them.
    pub(super) fn nested_right_joins(
        &mut self,
        kind: JoinKind,
        inner: FromClause,
    ) -> Result<Vec<FromJoin>, ParseError> {
        let on = if matches!(self.peek(), Token::On) {
            self.advance();
            Some(self.parse_expr(0)?)
        } else if matches!(kind, JoinKind::Inner) {
            return Err(self.err(String::from(
                "a parenthesised join on the right takes an ON condition here",
            )));
        } else {
            None
        };
        let mut joins = alloc::vec![FromJoin {
            kind: JoinKind::Cross,
            table: inner.primary,
            on: None,
            using_cols: None,
            natural: false,
            comma: false,
        }];
        joins.extend(inner.joins);
        if let (Some(on), Some(last)) = (on, joins.last_mut()) {
            last.kind = JoinKind::Inner;
            last.on = Some(match last.on.take() {
                Some(own) => Expr::Binary {
                    lhs: Box::new(own),
                    op: BinOp::And,
                    rhs: Box::new(on),
                },
                None => on,
            });
        }
        Ok(joins)
    }
}

/// Whether a parenthesised join on the right of a `kind` join is the same
/// join list: both inner or cross, nothing inside merging columns.
fn flattens(kind: JoinKind, inner: &FromClause) -> bool {
    matches!(kind, JoinKind::Inner | JoinKind::Cross)
        && inner.joins.iter().all(|j| {
            matches!(j.kind, JoinKind::Inner | JoinKind::Cross)
                && !j.natural
                && j.using_cols.is_none()
        })
}
