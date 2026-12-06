//! `REINDEX [(opts)] { INDEX | TABLE | SCHEMA | DATABASE | SYSTEM }
//! [CONCURRENTLY] [<name>]`.

use alloc::format;

use super::{ParseError, Parser};
use crate::ast::{MaintainKind, ReindexTarget, Statement};
use crate::lexer::Token;

impl Parser {
    #[inline(never)]
    pub(super) fn parse_reindex_tail(&mut self) -> Result<Statement, ParseError> {
        let verbose = self.reindex_verbose();
        let object = match self.peek() {
            Token::Table => Some(ReindexTarget::Table),
            Token::Index => Some(ReindexTarget::Index),
            Token::Ident(s) | Token::QuotedIdent(s) => match s.to_ascii_lowercase().as_str() {
                "schema" => Some(ReindexTarget::Schema),
                "database" => Some(ReindexTarget::Database),
                "system" => Some(ReindexTarget::System),
                _ => None,
            },
            _ => None,
        };
        let kind = match object {
            Some(object) => {
                self.advance();
                if verbose {
                    MaintainKind::ReindexVerbose(object)
                } else {
                    object.maintain_kind()
                }
            }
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
            kind.without_verbose(),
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

    fn reindex_verbose(&mut self) -> bool {
        if !matches!(self.peek(), Token::LParen) {
            return false;
        }
        self.advance();
        let mut verbose = false;
        let mut at_option = true;
        loop {
            if matches!(self.peek(), Token::LParen) {
                self.skip_paren_option_list();
                at_option = false;
                continue;
            }
            match self.advance() {
                Token::Ident(name) | Token::QuotedIdent(name)
                    if at_option && name.eq_ignore_ascii_case("verbose") =>
                {
                    verbose = self.explain_flag();
                    at_option = false;
                }
                Token::Comma => at_option = true,
                Token::RParen | Token::Eof => return verbose,
                _ => at_option = false,
            }
        }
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
