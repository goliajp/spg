//! The INTO a PL/pgSQL statement may carry: `SELECT … INTO`, an
//! `INSERT / UPDATE / DELETE … RETURNING … INTO`, and `EXECUTE … INTO …
//! USING`. Each takes `[STRICT] v [, w …]`; the statement itself is parsed
//! without the clause.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{PlPgSqlStmtKind, SelectStatement, Statement};
use crate::lexer::Token;

/// Whether `t` ends a PL/pgSQL statement at depth 0.
fn ends_statement(t: &Token) -> bool {
    matches!(t, Token::Semicolon | Token::Eof)
        || matches!(t, Token::Ident(s) if ["end", "else", "elsif"]
            .iter()
            .any(|k| s.eq_ignore_ascii_case(k)))
}

impl Parser {
    /// The targets from token `at` on: `[STRICT] v [, w …]`, as the names
    /// joined by `, `, whether STRICT, and the index past them.
    pub(super) fn targets_after_into(
        &self,
        at: usize,
    ) -> Result<(String, bool, usize), ParseError> {
        let mut i = at;
        let strict =
            matches!(self.tokens.get(i), Some(Token::Ident(s)) if s.eq_ignore_ascii_case("strict"));
        i += usize::from(strict);
        let mut vars = Vec::new();
        loop {
            let mut name = match self.tokens.get(i) {
                Some(Token::Ident(s) | Token::QuotedIdent(s)) => s.clone(),
                // a routine's `$n`
                Some(Token::Placeholder(n)) => alloc::format!("${n}"),
                other => {
                    return Err(self.err(alloc::format!(
                        "expected variable name after INTO, got {other:?}"
                    )));
                }
            };
            i += 1;
            if let (Some(Token::Dot), Some(Token::Ident(f) | Token::QuotedIdent(f))) =
                (self.tokens.get(i), self.tokens.get(i + 1))
            {
                name = alloc::format!("{name}.{f}");
                i += 2;
            }
            vars.push(name);
            if !matches!(self.tokens.get(i), Some(Token::Comma)) {
                return Ok((vars.join(", "), strict, i));
            }
            i += 1;
        }
    }

    /// The statement from `self.pos` with tokens `cut` left out, parsed by
    /// `parse`, which leaves the parser past the statement's end.
    fn parse_without<T>(
        &mut self,
        cut: core::ops::Range<usize>,
        parse: impl FnOnce(&mut Self) -> Result<T, ParseError>,
    ) -> Result<T, ParseError> {
        let mut depth = 0i32;
        let mut end = cut.end;
        while let Some(t) = self.tokens.get(end) {
            match t {
                Token::LParen => depth += 1,
                Token::RParen => depth -= 1,
                t if depth == 0 && ends_statement(t) => break,
                _ => {}
            }
            end += 1;
        }
        let mut rebuilt: Vec<Token> = self.tokens[self.pos..cut.start].to_vec();
        rebuilt.extend_from_slice(&self.tokens[cut.end..end]);
        rebuilt.push(Token::Eof);
        let saved = core::mem::replace(&mut self.tokens, rebuilt);
        let at = core::mem::replace(&mut self.pos, 0);
        if let Some(n) = self.needle_first.as_mut() {
            n.cut = Some((at, cut));
        }
        let parsed = parse(self);
        if let Some(n) = self.needle_first.as_mut() {
            n.cut = None;
        }
        self.tokens = saved;
        self.pos = if parsed.is_ok() { end } else { at };
        parsed
    }

    /// The first depth-0 INTO of the statement at `self.pos`, after token
    /// `after` when given (a DML statement's RETURNING).
    fn depth_zero_into(&self, after: Option<&str>) -> Option<usize> {
        let mut depth = 0i32;
        let mut armed = after.is_none();
        for (i, t) in self.tokens.iter().enumerate().skip(self.pos + 1) {
            match t {
                Token::LParen => depth += 1,
                Token::RParen => depth -= 1,
                t if depth == 0 && ends_statement(t) => return None,
                Token::Ident(s)
                    if depth == 0 && after.is_some_and(|a| s.eq_ignore_ascii_case(a)) =>
                {
                    armed = true;
                }
                Token::Into if depth == 0 && armed => return Some(i),
                _ => {}
            }
        }
        None
    }

    /// `SELECT <items> INTO [STRICT] <vars> [FROM …]`: the SELECT without
    /// its INTO, the targets and whether STRICT; `None` for a SELECT with
    /// no INTO.
    pub(super) fn try_parse_plpgsql_select_into(
        &mut self,
    ) -> Result<Option<(SelectStatement, String, bool)>, ParseError> {
        let Some(into_at) = self.depth_zero_into(None) else {
            return Ok(None);
        };
        let (var, strict, after) = self.targets_after_into(into_at + 1)?;
        let parsed = self.parse_without(into_at..after, Self::parse_select_stmt)?;
        let Statement::Select(body) = parsed else {
            return Err(self.err(alloc::format!(
                "expected a SELECT before INTO, got {parsed:?}"
            )));
        };
        Ok(Some((body, var, strict)))
    }

    /// `INSERT / UPDATE / DELETE … RETURNING … INTO [STRICT] <vars>`;
    /// `None` for a statement with no INTO after its RETURNING.
    pub(super) fn try_parse_plpgsql_dml_into(
        &mut self,
    ) -> Result<Option<PlPgSqlStmtKind>, ParseError> {
        let Some(into_at) = self.depth_zero_into(Some("returning")) else {
            return Ok(None);
        };
        let (var, strict, after) = self.targets_after_into(into_at + 1)?;
        let stmt = Box::new(self.parse_without(into_at..after, Self::parse_one_statement)?);
        Ok(Some(PlPgSqlStmtKind::DmlInto { stmt, var, strict }))
    }

    /// `EXECUTE <string_expr> [INTO [STRICT] <vars>] [USING <expr>, …]`,
    /// EXECUTE consumed; INTO and USING may come in either order.
    pub(super) fn parse_plpgsql_execute(&mut self) -> Result<PlPgSqlStmtKind, ParseError> {
        let sql = self.parse_expr(0)?;
        let (mut into, mut strict, mut using) = (None, false, Vec::new());
        loop {
            if matches!(self.peek(), Token::Into) && into.is_none() {
                let (var, s, after) = self.targets_after_into(self.pos + 1)?;
                (into, strict, self.pos) = (Some(var), s, after);
            } else if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("using"))
                && using.is_empty()
            {
                self.advance();
                using.push(self.parse_expr(0)?);
                while matches!(self.peek(), Token::Comma) {
                    self.advance();
                    using.push(self.parse_expr(0)?);
                }
            } else {
                return Ok(PlPgSqlStmtKind::ExecuteDynamic {
                    sql,
                    into,
                    strict,
                    using,
                });
            }
        }
    }
}
