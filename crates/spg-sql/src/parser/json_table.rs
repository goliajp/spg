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

    fn parse_json_string_literal(&mut self, what: &str) -> Result<String, ParseError> {
        match self.advance() {
            Token::String(s) => Ok(s),
            other => Err(self.err(alloc::format!(
                "expected {what} string literal, got {other:?}"
            ))),
        }
    }

    /// v7.39 (round 205) — `( <coldef> [, <coldef>]* )`.
    #[inline(never)]
    fn parse_json_table_columns(
        &mut self,
    ) -> Result<alloc::vec::Vec<crate::ast::JsonTableColumn>, ParseError> {
        if !matches!(self.peek(), Token::LParen) {
            return Err(self.err("expected '(' after COLUMNS".into()));
        }
        self.advance();
        let mut cols = Vec::new();
        loop {
            cols.push(self.parse_json_table_one_column()?);
            if matches!(self.peek(), Token::Comma) {
                self.advance();
                continue;
            }
            break;
        }
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(alloc::format!(
                "expected ')' after JSON_TABLE COLUMNS, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        Ok(cols)
    }

    fn parse_json_table_one_column(&mut self) -> Result<crate::ast::JsonTableColumn, ParseError> {
        use crate::ast::{JsonTableColumn, JsonTableOnBehavior};
        // NESTED [PATH] '<p>' COLUMNS (...)
        if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("nested")) {
            self.advance();
            if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("path")) {
                self.advance();
            }
            let path = self.parse_json_string_literal("NESTED PATH")?;
            if !matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("columns")) {
                return Err(self.err("expected COLUMNS after NESTED PATH".into()));
            }
            self.advance();
            let columns = self.parse_json_table_columns()?;
            return Ok(JsonTableColumn::Nested { path, columns });
        }
        // <name> ...
        let name = match self.advance() {
            Token::Ident(s) | Token::QuotedIdent(s) => s,
            other => {
                return Err(self.err(alloc::format!("expected column name, got {other:?}")));
            }
        };
        // <name> FOR ORDINALITY
        if matches!(self.peek(), Token::For) {
            self.advance();
            if !matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("ordinality")) {
                return Err(self.err("expected ORDINALITY after FOR".into()));
            }
            self.advance();
            return Ok(JsonTableColumn::Ordinality { name });
        }
        // <name> <type> [FORMAT JSON] {PATH '<p>' | EXISTS [PATH '<p>']} [WITH WRAPPER] [ON …]
        let ty = self.parse_column_type_name()?;
        let mut format_json = false;
        if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("format")) {
            self.advance();
            if !matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("json")) {
                return Err(self.err("expected JSON after FORMAT".into()));
            }
            self.advance();
            format_json = true;
        }
        let mut exists = false;
        if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("exists")) {
            self.advance();
            exists = true;
        }
        let mut path = alloc::format!("$.{name}");
        if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("path")) {
            self.advance();
            path = self.parse_json_string_literal("column PATH")?;
        }
        if !exists && matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("format")) {
            // `FORMAT JSON` after PATH (alternate placement).
            self.advance();
            if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("json")) {
                self.advance();
            }
            format_json = true;
        }
        let mut wrapper = false;
        if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("with")) {
            self.advance();
            // optional CONDITIONAL/UNCONDITIONAL
            if matches!(self.peek(), Token::Ident(s)
                if s.eq_ignore_ascii_case("unconditional")
                    || s.eq_ignore_ascii_case("conditional"))
            {
                self.advance();
            }
            if !matches!(self.peek(), Token::Ident(s)
                if s.eq_ignore_ascii_case("wrapper") || s.eq_ignore_ascii_case("array"))
            {
                return Err(self.err("expected WRAPPER after WITH".into()));
            }
            self.advance();
            // optional `ARRAY` after `WRAPPER`, or `WRAPPER` after `ARRAY`
            if matches!(self.peek(), Token::Ident(s)
                if s.eq_ignore_ascii_case("wrapper") || s.eq_ignore_ascii_case("array"))
            {
                self.advance();
            }
            wrapper = true;
        }
        // ON EMPTY / ON ERROR clauses (two, in any order).
        let mut on_empty = JsonTableOnBehavior::Null;
        let mut on_error = JsonTableOnBehavior::Null;
        for _ in 0..2 {
            let behavior = if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("error"))
            {
                self.advance();
                Some(JsonTableOnBehavior::Error)
            } else if matches!(self.peek(), Token::Null) {
                self.advance();
                Some(JsonTableOnBehavior::Null)
            } else if matches!(self.peek(), Token::Default) {
                self.advance();
                Some(JsonTableOnBehavior::Default(Box::new(self.parse_expr(0)?)))
            } else {
                None
            };
            let Some(behavior) = behavior else { break };
            // `ON {EMPTY|ERROR}`
            if !matches!(self.peek(), Token::On) {
                return Err(self.err("expected ON after JSON_TABLE column behavior".into()));
            }
            self.advance();
            if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("empty")) {
                self.advance();
                on_empty = behavior;
            } else if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("error")) {
                self.advance();
                on_error = behavior;
            } else {
                return Err(self.err("expected EMPTY or ERROR after ON".into()));
            }
        }
        Ok(JsonTableColumn::Regular {
            name,
            ty,
            path,
            exists,
            format_json,
            wrapper,
            on_empty,
            on_error,
        })
    }
}
