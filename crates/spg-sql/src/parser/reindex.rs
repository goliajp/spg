//! `REINDEX [(opts)] { INDEX | TABLE | SCHEMA | DATABASE | SYSTEM }
//! [CONCURRENTLY] [<name>]`.

use alloc::format;

use super::{ParseError, Parser};
use crate::ast::{MaintainKind, Statement};
use crate::lexer::Token;

impl Parser {
    #[inline(never)]
    pub(super) fn parse_reindex_tail(&mut self) -> Result<Statement, ParseError> {
        self.skip_paren_option_list();
        let word = |s: &str| match s.to_ascii_lowercase().as_str() {
            "index" | "table" => Some(MaintainKind::ReindexRelation),
            "schema" => Some(MaintainKind::ReindexSchema),
            "database" => Some(MaintainKind::ReindexDatabase),
            "system" => Some(MaintainKind::ReindexSystem),
            _ => None,
        };
        let kind = match self.peek() {
            // `TABLE` and `INDEX` lex as keywords, not identifiers.
            Token::Table | Token::Index => Some(MaintainKind::ReindexRelation),
            Token::Ident(s) | Token::QuotedIdent(s) => word(s),
            _ => None,
        };
        let kind = match kind {
            Some(kind) => {
                self.advance();
                kind
            }
            // PG requires the object type; anything else is the caller's
            // problem, not something to swallow.
            None if matches!(self.peek(), Token::Ident(_) | Token::QuotedIdent(_)) => {
                MaintainKind::ReindexRelation
            }
            None => MaintainKind::Whole,
        };
        // PG bars `REINDEX … CONCURRENTLY` inside a transaction block and
        // allows the plain form, so the modifier is recorded rather than
        // skipped. It still has no effect on how the reindex runs.
        let mut concurrently = false;
        if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("concurrently")) {
            self.advance();
            concurrently = true;
        }
        let target = if matches!(
            kind,
            MaintainKind::ReindexDatabase | MaintainKind::ReindexSystem
        ) {
            self.database_name_to_end()?
        } else {
            self.take_optional_maintain_name()
        };
        self.consume_until_statement_boundary();
        Ok(Statement::Maintain {
            kind,
            concurrently,
            target,
        })
    }

    /// A database is named by one identifier and nothing follows it.
    fn database_name_to_end(&mut self) -> Result<Option<alloc::string::String>, ParseError> {
        let name = match self.peek() {
            Token::Ident(s) | Token::QuotedIdent(s) => Some(s.clone()),
            _ => None,
        };
        if name.is_some() {
            self.advance();
        }
        match self.peek() {
            Token::Semicolon | Token::Eof => Ok(name),
            other => Err(self.err(format!("unexpected token {other:?}"))),
        }
    }
}
