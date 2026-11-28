//! `JSON_TABLE(doc, 'row path' [PASSING …] COLUMNS (…)) [AS alias]` in FROM.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{Expr, TableRef};
use crate::lexer::Token;

impl Parser {
    /// v7.39 (round 205, JSON_TABLE) — parse
    /// `JSON_TABLE(<doc>, '<row_path>' [PASSING …] COLUMNS (<coldefs>))
    /// [AS <alias>]`. The COLUMNS list is a recursive tree (NESTED
    /// PATH nests another COLUMNS). Out-of-line (FROM recursion chain).
    #[inline(never)]
    pub(super) fn parse_json_table_ref(&mut self) -> Result<TableRef, ParseError> {
        self.advance(); // json_table
        self.advance(); // (
        let doc = Box::new(self.parse_expr(0)?);
        self.expect_comma_json_table()?;
        let row_path = self.parse_json_string_literal("JSON_TABLE row path")?;
        // Optional `PASSING <expr> AS <name> [, …]`.
        let mut passing: Vec<(String, Expr)> = Vec::new();
        if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("passing")) {
            self.advance();
            loop {
                let e = self.parse_expr(0)?;
                if !matches!(self.peek(), Token::As) {
                    return Err(self.err("expected AS after JSON_TABLE PASSING value".into()));
                }
                self.advance();
                let vname = match self.advance() {
                    Token::Ident(s) | Token::QuotedIdent(s) => s,
                    other => {
                        return Err(self.err(alloc::format!(
                            "expected PASSING variable name, got {other:?}"
                        )));
                    }
                };
                passing.push((vname, e));
                if matches!(self.peek(), Token::Comma) {
                    self.advance();
                    continue;
                }
                break;
            }
        }
        if !matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("columns")) {
            return Err(self.err("expected COLUMNS in JSON_TABLE".into()));
        }
        self.advance();
        let columns = self.parse_json_table_columns()?;
        let on_error = self.json_table_on_error()?;
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(alloc::format!(
                "expected ')' to close JSON_TABLE, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let (alias_ident, column_aliases) = self.parse_optional_alias_with_columns()?;
        let name = alias_ident
            .clone()
            .unwrap_or_else(|| String::from("json_table"));
        Ok(TableRef {
            qualified: false,
            token: crate::ast::SrcToken::NONE,
            name,
            alias: alias_ident,
            only: false,
            as_of_segment: None,
            unnest_expr: None,
            unnest_column_aliases: column_aliases,
            with_ordinality: false,
            generate_series_args: None,
            lateral_subquery: None,
            jsonb_each_text_arg: None,
            table_fn_call: None,
            rows_from: None,
            json_table: Some(Box::new(crate::ast::JsonTable {
                doc,
                row_path,
                columns,
                passing,
                on_error,
            })),
            ..Default::default()
        })
    }

    fn expect_comma_json_table(&mut self) -> Result<(), ParseError> {
        if !matches!(self.peek(), Token::Comma) {
            return Err(self.err(alloc::format!(
                "expected ',' after JSON_TABLE document, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        Ok(())
    }

    pub(super) fn parse_json_string_literal(&mut self, what: &str) -> Result<String, ParseError> {
        match self.advance() {
            Token::String(s) => Ok(s),
            other => Err(self.err(alloc::format!(
                "expected {what} string literal, got {other:?}"
            ))),
        }
    }
}
