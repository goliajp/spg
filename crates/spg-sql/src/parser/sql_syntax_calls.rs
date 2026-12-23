//! The calls SQL writes in a syntax of its own: `POSITION(s IN t)`,
//! `TRIM([BOTH|LEADING|TRAILING] [c] FROM t)`, `SUBSTRING(t FROM a FOR b)`,
//! `SUBSTRING(t SIMILAR p ESCAPE e)` and `OVERLAY(t PLACING r FROM a FOR b)`.
//! Each is lowered onto the built-in it calls and marked `CallSyntax::Sql`,
//! so it is written back in its own syntax, and it calls the built-in
//! whatever functions of that name the search path holds.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::older_calls::Spelling;
use super::{ParseError, Parser};
use crate::ast::{CallSyntax, Expr, Literal};
use crate::lexer::Token;

pub(super) fn sql_call(name: &str, args: Vec<Expr>) -> Expr {
    Expr::FunctionCall {
        syntax: CallSyntax::Sql,
        name: String::from(name),
        args,
    }
}

impl Parser {
    pub(super) fn close_sql_call(&mut self, what: &str) -> Result<(), ParseError> {
        if !matches!(self.peek(), Token::RParen) {
            return Err(self.err(format!(
                "expected ')' to close {what}, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        Ok(())
    }

    /// Refuses the comma of `position(a, b)` when `bare`: PostgreSQL and
    /// MySQL know that spelling as `POSITION(a IN b)` only, and a release
    /// before 9.2.0 took it for that, with the arguments the other way round
    /// than the function `"position"` has them.
    pub(super) fn refuse_bare_position(&self, bare: bool) -> Result<(), ParseError> {
        if bare && self.needle_first.is_none() && matches!(self.peek(), Token::Comma) {
            return Err(self.err("expected IN in POSITION(... IN ...), got ','".into()));
        }
        Ok(())
    }

    /// Whether the call that is next is written with `position` bare.
    pub(super) fn at_bare_position(&self) -> bool {
        matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("position"))
    }

    /// A call whose own syntax starts right after `(`: POSITION and the
    /// keyword forms of TRIM. `None` leaves the rest of the argument list,
    /// with anything already read pushed onto `args`, to the caller.
    pub(super) fn parse_sql_syntax_head(
        &mut self,
        first: &str,
        spelling: Spelling,
        args: &mut Vec<Expr>,
    ) -> Result<Option<Expr>, ParseError> {
        // IN separates the arguments, so the substring parses with the
        // IN-tail suppressed; `"position"(t, s)` calls the function
        if first.eq_ignore_ascii_case("position") && !matches!(self.peek(), Token::RParen) {
            let opened = self.pos - 1;
            let older = self.at_older_position(spelling);
            let saved = self.suppress_in_tail;
            self.suppress_in_tail = true;
            let needle = self.parse_expr(0);
            self.suppress_in_tail = saved;
            let needle = needle?;
            if matches!(self.peek(), Token::In) {
                self.advance();
                let haystack = self.parse_expr(0)?;
                self.close_sql_call("POSITION")?;
                return Ok(Some(sql_call("position", alloc::vec![haystack, needle])));
            }
            if older && matches!(self.peek(), Token::Comma) {
                let call = self.finish_older_position(spelling, opened, needle)?;
                return Ok(Some(call));
            }
            self.refuse_bare_position(spelling == Spelling::Bare)?;
            args.push(needle);
            if matches!(self.peek(), Token::Comma) {
                self.advance();
            }
            return Ok(None);
        }
        if !first.eq_ignore_ascii_case("trim") {
            return Ok(None);
        }
        let mode = match self.peek() {
            Token::Ident(k) if k.eq_ignore_ascii_case("both") => "btrim",
            Token::Ident(k) if k.eq_ignore_ascii_case("leading") => "ltrim",
            Token::Ident(k) if k.eq_ignore_ascii_case("trailing") => "rtrim",
            Token::From => "btrim",
            _ => return Ok(None),
        };
        if !matches!(self.peek(), Token::From) {
            self.advance();
        }
        let chars = if matches!(self.peek(), Token::From) {
            None
        } else {
            Some(self.parse_expr(0)?)
        };
        if !matches!(self.peek(), Token::From) {
            return Err(self.err(format!(
                "expected FROM in TRIM([BOTH|LEADING|TRAILING] [chars] FROM str), got {:?}",
                self.peek()
            )));
        }
        self.advance();
        let mut trim_args = alloc::vec![self.parse_expr(0)?];
        // `TRIM(BOTH FROM t, c)` names the characters after the string
        if chars.is_none() && matches!(self.peek(), Token::Comma) {
            self.advance();
            trim_args.push(self.parse_expr(0)?);
        }
        trim_args.extend(chars);
        self.close_sql_call("TRIM")?;
        Ok(Some(sql_call(mode, trim_args)))
    }

    /// A call whose own syntax follows its first argument: SUBSTRING's
    /// FROM / FOR and SIMILAR, OVERLAY's PLACING, and `TRIM(c FROM t)`.
    pub(super) fn parse_sql_syntax_tail(
        &mut self,
        first: &str,
        args: &mut Vec<Expr>,
    ) -> Result<Option<Expr>, ParseError> {
        if args.len() != 1 {
            return Ok(None);
        }
        let substring =
            first.eq_ignore_ascii_case("substring") || first.eq_ignore_ascii_case("substr");
        if substring && matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("similar"))
        {
            self.advance();
            let pattern = self.parse_expr(0)?;
            if !matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("escape")) {
                return Err(self.err(format!(
                    "expected ESCAPE in substring(... SIMILAR ...), got {:?}",
                    self.peek()
                )));
            }
            self.advance();
            let esc = self.parse_expr(0)?;
            self.close_sql_call("substring(... SIMILAR ...)")?;
            args.push(pattern);
            args.push(esc);
            return Ok(Some(sql_call("__substring_similar", core::mem::take(args))));
        }
        // `SUBSTRING(t FOR n)` starts FROM 1
        if substring && matches!(self.peek(), Token::From | Token::For) {
            if matches!(self.peek(), Token::From) {
                self.advance();
                args.push(self.parse_expr(0)?);
            } else {
                args.push(Expr::Literal(Literal::Integer(1)));
            }
            if matches!(self.peek(), Token::For) {
                self.advance();
                args.push(self.parse_expr(0)?);
            }
            self.close_sql_call("substring(... FROM ... [FOR ...])")?;
            let name = first.to_ascii_lowercase();
            return Ok(Some(sql_call(&name, core::mem::take(args))));
        }
        if first.eq_ignore_ascii_case("overlay")
            && matches!(self.peek(), Token::Ident(kw) if kw == "placing")
        {
            self.advance();
            args.push(self.parse_expr(0)?);
            if !matches!(self.peek(), Token::From) {
                return Err(self.err(format!(
                    "expected FROM in overlay(... PLACING ... FROM ...), got {:?}",
                    self.peek()
                )));
            }
            self.advance();
            args.push(self.parse_expr(0)?);
            if matches!(self.peek(), Token::For) {
                self.advance();
                args.push(self.parse_expr(0)?);
            }
            self.close_sql_call("overlay(... PLACING ... FROM ... [FOR ...])")?;
            return Ok(Some(sql_call("overlay", core::mem::take(args))));
        }
        if first.eq_ignore_ascii_case("trim") && matches!(self.peek(), Token::From) {
            self.advance();
            let target = self.parse_expr(0)?;
            self.close_sql_call("TRIM(chars FROM str)")?;
            let chars = args.pop().expect("one arg");
            return Ok(Some(sql_call("btrim", alloc::vec![target, chars])));
        }
        Ok(None)
    }
}
