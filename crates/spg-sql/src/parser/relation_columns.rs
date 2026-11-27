//! A relation with a column list, `FROM t AS x(a, b)`, which renames its
//! leading columns: carried as the derived table `(SELECT * FROM t)
//! x(a, b)`, which the engine renames as it does any derived table.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{FromClause, SelectItem, SelectStatement, TableRef};
use crate::lexer::Token;

impl Parser {
    /// `t` with the column list after its alias, and a sample clause after
    /// that; kept out of the relation's own frame, which nested queries
    /// recurse through.
    #[inline(never)]
    pub(super) fn finish_relation(&mut self, t: TableRef) -> Result<TableRef, ParseError> {
        let cols = self.relation_column_list(t.alias.is_some())?;
        if !cols.is_empty() {
            self.parse_tablesample()?;
        }
        Ok(renamed(t, cols))
    }

    /// The column list after a relation's alias, empty when none is
    /// written.
    fn relation_column_list(&mut self, aliased: bool) -> Result<Vec<String>, ParseError> {
        if !aliased || !matches!(self.peek(), Token::LParen) {
            return Ok(Vec::new());
        }
        self.advance();
        let mut cols = Vec::new();
        loop {
            cols.push(self.expect_ident_like()?);
            match self.advance() {
                Token::Comma => {}
                Token::RParen => return Ok(cols),
                other => {
                    return Err(self.err(alloc::format!(
                        "expected ',' or ')' in a column list, got {other:?}"
                    )));
                }
            }
        }
    }
}

/// `t` with the column list `cols`; `t` itself when there is none.
fn renamed(t: TableRef, cols: Vec<String>) -> TableRef {
    if cols.is_empty() {
        return t;
    }
    let alias = t.alias.clone();
    let relation = TableRef { alias: None, ..t };
    let body = SelectStatement {
        items: alloc::vec![SelectItem::Wildcard],
        from: Some(FromClause {
            primary: relation,
            joins: Vec::new(),
        }),
        ..Default::default()
    };
    TableRef {
        name: alias.clone().unwrap_or_default(),
        alias,
        lateral_subquery: Some(Box::new(body)),
        unnest_column_aliases: cols,
        renamed_relation: true,
        ..Default::default()
    }
}
