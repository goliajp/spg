//! PL/pgSQL's FOR loops: over a query's rows, an EXECUTE's, or a range of
//! integers.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{Expr, PlPgSqlStmtKind};
use crate::lexer::Token;

impl Parser {
    /// `FOR target [, …] IN … LOOP … END LOOP`, when the statement is one.
    pub(super) fn try_parse_for(
        &mut self,
        label: Option<String>,
    ) -> Result<Option<PlPgSqlStmtKind>, ParseError> {
        if !matches!(self.peek(), Token::For) {
            return Ok(None);
        }
        if let Some(over_cursor) = self.try_parse_for_cursor(label.as_deref())? {
            return Ok(Some(over_cursor));
        }
        self.advance();
        let mut targets: Vec<String> = Vec::new();
        let first = self.pos;
        loop {
            let at = self.pos;
            let mut name = self.expect_ident_like()?;
            if matches!(self.peek(), Token::Dot) {
                self.advance();
                name = format!("{name}.{}", self.expect_ident_like()?);
            }
            let record = self.is_record(&name);
            if record && !targets.is_empty() {
                return Err(self.err_at(at, format!("\"{name}\" is not a scalar variable")));
            }
            targets.push(name);
            if record || !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
        }
        if !matches!(self.peek(), Token::In) {
            return Err(self.err(format!("expected IN, got {:?}", self.peek())));
        }
        self.advance();
        let var = targets.join(", ");
        if matches!(self.peek(), Token::Ident(w) if w.eq_ignore_ascii_case("execute")) {
            self.advance();
            let (sql_expr, using) = self.up_to_loop(|p| {
                let sql = p.parse_expr(0)?;
                Ok((sql, p.parse_using()?))
            })?;
            let body = self.parse_loop_body(label.as_deref())?;
            return Ok(Some(PlPgSqlStmtKind::ForExecute {
                var,
                sql_expr,
                using,
                body,
                label,
            }));
        }
        if self.range_before_loop() {
            if targets.len() > 1 {
                let msg = String::from("integer FOR loop must have only one target variable");
                return Err(self.err_at(first, msg));
            }
            let reverse =
                matches!(self.peek(), Token::Ident(w) if w.eq_ignore_ascii_case("reverse"));
            if reverse {
                self.advance();
            }
            let (start, end) = self.up_to_loop(|p| {
                let start = p.parse_expr(0)?;
                if !matches!(p.peek(), Token::DotDot) {
                    return Err(p.err(format!("expected .., got {:?}", p.peek())));
                }
                p.advance();
                Ok((start, p.parse_expr(0)?))
            })?;
            let body = self.parse_loop_body(label.as_deref())?;
            return Ok(Some(PlPgSqlStmtKind::ForRange {
                var,
                start,
                end,
                reverse,
                body,
                label,
            }));
        }
        let query = Box::new(self.up_to_loop(Self::parse_one_statement)?);
        let body = self.parse_loop_body(label.as_deref())?;
        Ok(Some(PlPgSqlStmtKind::ForQuery {
            var,
            query,
            body,
            label,
        }))
    }

    /// `[USING expr, …]`.
    pub(super) fn parse_using(&mut self) -> Result<Vec<Expr>, ParseError> {
        let mut using = Vec::new();
        if matches!(self.peek(), Token::Ident(w) if w.eq_ignore_ascii_case("using")) {
            self.advance();
            using.push(self.parse_expr(0)?);
            while matches!(self.peek(), Token::Comma) {
                self.advance();
                using.push(self.parse_expr(0)?);
            }
        }
        Ok(using)
    }

    /// The LOOP that ends the head of the FOR being read.
    fn loop_after(&self) -> Option<usize> {
        let mut depth = 0i32;
        (self.pos..self.tokens.len()).find(|i| {
            match &self.tokens[*i] {
                Token::LParen => depth += 1,
                Token::RParen => depth -= 1,
                Token::Ident(w) if depth == 0 => return w.eq_ignore_ascii_case("loop"),
                _ => {}
            }
            false
        })
    }

    fn range_before_loop(&self) -> bool {
        let end = self.loop_after().unwrap_or(self.tokens.len());
        let mut depth = 0i32;
        self.tokens[self.pos..end].iter().any(|t| {
            match t {
                Token::LParen => depth += 1,
                Token::RParen => depth -= 1,
                Token::DotDot => return depth == 0,
                _ => {}
            }
            false
        })
    }

    /// What `parse` reads of the head, whose LOOP would be read as an alias.
    fn up_to_loop<T>(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Result<T, ParseError>,
    ) -> Result<T, ParseError> {
        let Some(at) = self.loop_after() else {
            return Err(self.err(format!("expected LOOP, got {:?}", self.peek())));
        };
        let word = core::mem::replace(&mut self.tokens[at], Token::Semicolon);
        let parsed = parse(self);
        let reached = self.pos;
        self.tokens[at] = word;
        let parsed = parsed?;
        if reached != at {
            return Err(self.err(format!("expected LOOP, got {:?}", self.peek())));
        }
        self.advance();
        Ok(parsed)
    }

    fn parse_loop_body(
        &mut self,
        label: Option<&str>,
    ) -> Result<Vec<crate::ast::PlPgSqlStmt>, ParseError> {
        let body = self.parse_plpgsql_stmt_list_until_end()?;
        self.expect_end_loop(label, "FOR")?;
        Ok(body)
    }
}
