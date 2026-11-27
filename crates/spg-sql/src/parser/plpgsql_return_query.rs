//! `RETURN QUERY INSERT … RETURNING …` (or UPDATE, DELETE, MERGE):
//! PostgreSQL 18.6 returns the rows the statement's RETURNING gives. It is
//! held as the equivalent `WITH q AS (<statement>) SELECT * FROM q`, a
//! SELECT as every other RETURN QUERY is.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{Cte, CteBody, FromClause, SelectItem, SelectStatement, Statement, TableRef};
use crate::lexer::Token;

/// The name the statement's rows are read under.
const ROWS: &str = "spg_return_query";

impl Parser {
    /// The data-modifying statement starting here, as that SELECT; `None`
    /// when none does.
    pub(super) fn parse_return_query_write(
        &mut self,
    ) -> Result<Option<SelectStatement>, ParseError> {
        let word = |p: &Self, w: &str| matches!(p.peek(), Token::Ident(s) | Token::QuotedIdent(s) if s.eq_ignore_ascii_case(w));
        let writes = matches!(self.peek(), Token::Insert)
            || ["update", "delete", "merge"].iter().any(|w| word(self, w));
        if !writes {
            return Ok(None);
        }
        let body = match self.parse_one_statement()? {
            Statement::Insert(s) => CteBody::Insert(Box::new(s)),
            Statement::Update(s) => CteBody::Update(Box::new(s)),
            Statement::Delete(s) => CteBody::Delete(Box::new(s)),
            Statement::Merge(s) => CteBody::Merge(Box::new(s)),
            other => {
                return Err(self.err(format!("expected a query after RETURN QUERY, got {other}")));
            }
        };
        let cte = Cte {
            name: String::from(ROWS),
            body,
            recursive: false,
            column_overrides: Vec::new(),
            search: None,
            cycle: None,
            view: None,
            materialized: None,
        };
        let primary = TableRef {
            name: String::from(ROWS),
            ..TableRef::default()
        };
        Ok(Some(SelectStatement {
            items: alloc::vec![SelectItem::Wildcard],
            from: Some(FromClause {
                primary,
                joins: Vec::new(),
            }),
            ctes: alloc::vec![cte],
            ..SelectStatement::default()
        }))
    }
}
