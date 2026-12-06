//! `EXPLAIN`, its options, and the legacy `EXPLAIN [ANALYZE] [VERBOSE]`.

use alloc::boxed::Box;
use alloc::format;

use super::{ParseError, Parser};
use crate::ast::{ExplainFormat, ExplainStatement, Statement};
use crate::lexer::Token;

impl Parser {
    /// `EXPLAIN [(option, …) | ANALYZE] [VERBOSE] <statement>`, the cursor at
    /// the word; MySQL's `EXPLAIN t` describes a table.
    #[inline(never)]
    pub(super) fn parse_explain(&mut self) -> Result<Statement, ParseError> {
        if let Some(s) = self.mysql_describe()? {
            return Ok(s);
        }
        self.advance();
        let mut e = ExplainStatement {
            analyze: false,
            inner: Box::new(Statement::Empty),
            suggest: false,
            costs_off: false,
            buffers: false,
            timing_off: false,
            settings: false,
            wal: false,
            summary_off: false,
            format: ExplainFormat::Text,
            verbose: false,
        };
        if matches!(self.peek(), Token::LParen) {
            self.advance();
            loop {
                self.parse_explain_option(&mut e)?;
                if !matches!(self.peek(), Token::Comma) {
                    break;
                }
                self.advance();
            }
            if !matches!(self.peek(), Token::RParen) {
                return Err(self.err(format!(
                    "expected ')' after EXPLAIN options, got {:?}",
                    self.peek()
                )));
            }
            self.advance();
        } else if let Token::Ident(s) | Token::QuotedIdent(s) = self.peek()
            && (s.eq_ignore_ascii_case("analyze") || s.eq_ignore_ascii_case("analyse"))
        {
            self.advance();
            e.analyze = true;
        }
        e.verbose |= self.explain_verbose_word();
        *e.inner = self.parse_explained()?;
        Ok(Statement::Explain(e))
    }

    /// The statement explained: a query, a WITH query or a change of rows.
    fn parse_explained(&mut self) -> Result<Statement, ParseError> {
        let inner = match self.peek().clone() {
            Token::Ident(s) if s.eq_ignore_ascii_case("with") => {
                self.advance();
                self.parse_with_cte_then_select()?
            }
            Token::Insert => self.parse_insert_stmt(false)?,
            Token::Ident(s) if s.eq_ignore_ascii_case("update") => {
                self.advance();
                self.parse_update_after_keyword()?
            }
            Token::Ident(s) if s.eq_ignore_ascii_case("delete") => {
                self.advance();
                self.parse_delete_after_keyword()?
            }
            Token::Ident(s) if s.eq_ignore_ascii_case("merge") => {
                self.advance();
                self.parse_merge_after_keyword()?
            }
            _ => self.parse_select_stmt()?,
        };
        if matches!(
            inner,
            Statement::Select(_)
                | Statement::Insert(_)
                | Statement::Update(_)
                | Statement::Delete(_)
                | Statement::Merge(_)
        ) {
            return Ok(inner);
        }
        Err(self.err(format!(
            "EXPLAIN body must be SELECT / INSERT / UPDATE / DELETE / MERGE, got {inner:?}"
        )))
    }

    /// One `name [value]` of the parenthesised list.
    fn parse_explain_option(&mut self, e: &mut ExplainStatement) -> Result<(), ParseError> {
        let opt = match self.peek().clone() {
            Token::Ident(s) | Token::QuotedIdent(s) => s,
            other => {
                return Err(self.err(format!(
                    "expected option keyword inside EXPLAIN (…), got {other:?}"
                )));
            }
        };
        self.advance();
        match opt.to_ascii_lowercase().as_str() {
            "suggest" => e.suggest = true,
            "costs" => e.costs_off = !self.explain_flag(),
            "analyze" | "analyse" => e.analyze = self.explain_flag(),
            "buffers" => e.buffers = self.explain_flag(),
            "timing" => e.timing_off = !self.explain_flag(),
            "settings" => e.settings = true,
            "wal" => e.wal = true,
            "summary" => e.summary_off = !self.explain_flag(),
            "verbose" => e.verbose = self.explain_flag(),
            "format" => {
                if let Token::Ident(v) | Token::QuotedIdent(v) = self.peek().clone() {
                    self.advance();
                    e.format = match v.to_ascii_lowercase().as_str() {
                        "text" => ExplainFormat::Text,
                        "json" => ExplainFormat::Json,
                        "xml" => ExplainFormat::Xml,
                        "yaml" => ExplainFormat::Yaml,
                        other => {
                            return Err(self.err(format!(
                                "EXPLAIN (FORMAT …): unknown format {other:?}; \
                                 supports text, json, xml, yaml"
                            )));
                        }
                    };
                }
            }
            _ => {
                return Err(self.err(format!(
                    "unknown EXPLAIN option {opt:?}; supports ANALYZE, COSTS, BUFFERS, TIMING, SETTINGS, WAL, SUGGEST, VERBOSE, FORMAT, SUMMARY"
                )));
            }
        }
        Ok(())
    }

    /// An option's optional boolean (`ON`, `OFF`, `TRUE`, `FALSE`, `1`,
    /// `0`); bare, it is on.
    pub(super) fn explain_flag(&mut self) -> bool {
        let value = match self.peek() {
            Token::On | Token::True => true,
            Token::False => false,
            Token::Ident(v) | Token::QuotedIdent(v) if v.eq_ignore_ascii_case("true") => true,
            Token::Ident(v) | Token::QuotedIdent(v)
                if v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("false") =>
            {
                false
            }
            Token::Integer(n) if *n == 0 || *n == 1 => *n == 1,
            _ => return true,
        };
        self.advance();
        value
    }

    /// `VERBOSE` after `EXPLAIN [ANALYZE]`, the form without parentheses.
    pub(super) fn explain_verbose_word(&mut self) -> bool {
        let verbose = matches!(self.peek(), Token::Ident(w) | Token::QuotedIdent(w) if w.eq_ignore_ascii_case("verbose"));
        if verbose {
            self.advance();
        }
        verbose
    }
}
