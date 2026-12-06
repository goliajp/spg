//! `VACUUM [(option [value], …)] [FULL] [FREEZE] [VERBOSE] [ANALYZE]
//! [table [(columns)], …]` and `ANALYZE [(option, …)] [VERBOSE]
//! [table [(columns)], …]`.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{MaintainedRelation, MysqlTableOperation, Statement};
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
                    _ => break,
                },
                _ => break,
            }
        }
        Ok(Statement::Vacuum {
            tables: self.parse_maintained_relations()?,
            full,
            analyze,
        })
    }

    /// After the `ANALYZE` keyword (and MySQL's `TABLE`).
    pub(super) fn parse_analyze(&mut self) -> Result<Statement, ParseError> {
        // MySQL spells it `ANALYZE [LOCAL | NO_WRITE_TO_BINLOG] TABLE t`; the executor answers it
        // MySQL's way. A bare `local` is PostgreSQL's table of that name.
        let binlog_word = |t: &Token| matches!(t, Token::Ident(w) if w.eq_ignore_ascii_case("local") || w.eq_ignore_ascii_case("no_write_to_binlog"));
        if binlog_word(self.peek()) && matches!(self.tokens.get(self.pos + 1), Some(Token::Table)) {
            self.advance();
        }
        if matches!(self.peek(), Token::Table) {
            self.advance();
        }
        if matches!(self.peek(), Token::LParen) {
            self.advance();
            loop {
                let option = match self.advance() {
                    Token::Ident(w) | Token::QuotedIdent(w) => w.to_ascii_lowercase(),
                    _ => return Err(self.err_at(self.pos - 1, String::from("unexpected token"))),
                };
                if !["verbose", "skip_locked", "buffer_usage_limit"].contains(&option.as_str()) {
                    let message = alloc::format!("unrecognized ANALYZE option \"{option}\"");
                    return Err(self.err_at(self.pos - 1, message));
                }
                while !matches!(self.peek(), Token::Comma | Token::RParen | Token::Eof) {
                    self.advance();
                }
                if matches!(self.advance(), Token::RParen) {
                    break;
                }
            }
        } else if matches!(self.peek(), Token::Ident(w) if w.eq_ignore_ascii_case("verbose")) {
            self.advance();
        }
        Ok(Statement::Analyze(self.parse_maintained_relations()?))
    }

    pub(super) fn parse_mysql_maintenance(&mut self, verb: &str) -> Result<Statement, ParseError> {
        use MysqlTableOperation::{Check, Flush, Optimize};
        let operation = match verb {
            "check" => Check,
            "optimize" => Optimize,
            "flush" => Flush,
            _ => unreachable!("only parsed maintenance keywords reach this arm"),
        };
        self.advance();
        if operation != Check && (self.at_word("local") || self.at_word("no_write_to_binlog")) {
            self.advance();
        }
        let noun = if operation == Flush {
            Token::Tables
        } else {
            Token::Table
        };
        if *self.peek() != noun {
            return Err(self.err(alloc::format!("expected {noun:?} after {verb}")));
        }
        self.advance();
        let tables = self.parse_maintained_relations()?;
        if (tables.is_empty() && operation != Flush) || tables.iter().any(|t| !t.columns.is_empty())
        {
            return Err(self.err(alloc::format!("expected table names for {verb}")));
        }
        Ok(Statement::MysqlMaintain(operation, tables))
    }

    /// The relations a VACUUM or ANALYZE names, each with its column list.
    fn parse_maintained_relations(&mut self) -> Result<Vec<MaintainedRelation>, ParseError> {
        let mut relations = Vec::new();
        while !matches!(self.peek(), Token::Eof | Token::Semicolon) {
            if !relations.is_empty() && !matches!(self.advance(), Token::Comma) {
                return Err(self.err_at(self.pos - 1, String::from("unexpected token")));
            }
            let name = self.expect_relation_name()?;
            let mut columns = Vec::new();
            if matches!(self.peek(), Token::LParen) {
                self.advance();
                loop {
                    columns.push(self.expect_ident_like()?);
                    match self.advance() {
                        Token::Comma => {}
                        Token::RParen => break,
                        _ => {
                            return Err(self.err_at(self.pos - 1, String::from("unexpected token")));
                        }
                    }
                }
            }
            relations.push(MaintainedRelation { name, columns });
        }
        Ok(relations)
    }
}
