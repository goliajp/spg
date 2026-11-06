//! `CREATE UNLOGGED …`.

use alloc::string::String;

use super::{ParseError, Parser};
use crate::ast::Statement;
use crate::lexer::Token;

/// A refusal PostgreSQL's grammar raises without a position.
pub(super) fn unplaced(message: &str) -> ParseError {
    ParseError {
        message: String::from(message),
        token_pos: usize::MAX,
        body_pos: None,
    }
}

impl Parser {
    /// After `CREATE UNLOGGED`: a table (also `AS …`) or a sequence.
    pub(super) fn parse_create_unlogged(&mut self) -> Result<Statement, ParseError> {
        if matches!(self.peek(), Token::Table) {
            let mut stmt = self.parse_create_table_stmt_after_create()?;
            match &mut stmt {
                Statement::CreateTable(c) if c.partition_by.is_some() => {
                    return Err(unplaced("partitioned tables cannot be unlogged"));
                }
                Statement::CreateTable(c) => c.unlogged = true,
                Statement::CreateMaterializedView(m) => m.unlogged = true,
                _ => {}
            }
            return Ok(stmt);
        }
        if self.peek_keyword_ident("sequence") {
            self.advance();
            let mut stmt = self.parse_create_sequence_after_keyword(false)?;
            if let Statement::CreateSequence(s) = &mut stmt {
                s.unlogged = true;
            }
            return Ok(stmt);
        }
        if self.peek_keyword_ident("view") {
            return Err(unplaced(
                "views cannot be unlogged because they do not have storage",
            ));
        }
        if self.peek_keyword_ident("materialized") {
            return Err(unplaced("materialized views cannot be unlogged"));
        }
        Err(self.err(alloc::format!("syntax error at or near {:?}", self.peek())))
    }
}
