//! `VACUUM [(option [value], …)] [FULL] [FREEZE] [VERBOSE] [ANALYZE]
//! [table [(columns)]]`.

use alloc::string::ToString;

use super::{ParseError, Parser};
use crate::ast::Statement;
use crate::lexer::Token;

/// PostgreSQL 18's VACUUM options. Only FULL and ANALYZE change what SPG
/// does; the rest are accepted, as their work has no counterpart here.
const OPTIONS: &[&str] = &[
    "verbose",
    "analyze",
    "analyse",
    "freeze",
    "full",
    "disable_page_skipping",
    "skip_locked",
    "index_cleanup",
    "process_main",
    "process_toast",
    "truncate",
    "parallel",
    "skip_database_stats",
    "only_database_stats",
    "buffer_usage_limit",
];

impl Parser {
    /// After the `VACUUM` keyword.
    pub(super) fn parse_vacuum(&mut self) -> Result<Statement, ParseError> {
        let mut full = false;
        let mut analyze = false;
        if matches!(self.peek(), Token::LParen) {
            self.advance();
            loop {
                let option = match self.advance() {
                    Token::Full => "full".to_string(),
                    Token::Ident(w) | Token::QuotedIdent(w) => w.to_ascii_lowercase(),
                    other => {
                        return Err(self.err(alloc::format!("syntax error at or near {other:?}")));
                    }
                };
                if !OPTIONS.contains(&option.as_str()) {
                    return Err(self.err(alloc::format!("unrecognized VACUUM option \"{option}\"")));
                }
                // an option's value runs to the next comma; a boolean one
                // may be switched off
                let mut on = true;
                while !matches!(self.peek(), Token::Comma | Token::RParen | Token::Eof) {
                    match self.advance() {
                        Token::False | Token::Integer(0) => on = false,
                        Token::Ident(w) if w.eq_ignore_ascii_case("off") => on = false,
                        _ => {}
                    }
                }
                match option.as_str() {
                    "full" => full = on,
                    "analyze" | "analyse" => analyze = on,
                    _ => {}
                }
                match self.advance() {
                    Token::Comma => {}
                    Token::RParen => break,
                    other => {
                        return Err(self.err(alloc::format!("syntax error at or near {other:?}")));
                    }
                }
            }
        }
        let mut table = None;
        loop {
            match self.peek() {
                // `FULL` lexes as a keyword, not an identifier
                Token::Full => {
                    full = true;
                    self.advance();
                }
                Token::Ident(w) | Token::QuotedIdent(w) => match w.to_ascii_lowercase().as_str() {
                    "full" => {
                        full = true;
                        self.advance();
                    }
                    "freeze" | "verbose" => {
                        self.advance();
                    }
                    "analyze" | "analyse" => {
                        analyze = true;
                        self.advance();
                    }
                    _ => {
                        table = Some(self.expect_relation_name()?);
                        break;
                    }
                },
                _ => break,
            }
        }
        // a column list, which ANALYZE takes per column
        self.consume_until_statement_boundary();
        Ok(Statement::Vacuum {
            table,
            full,
            analyze,
        })
    }
}
