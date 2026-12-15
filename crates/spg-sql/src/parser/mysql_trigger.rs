//! A MySQL trigger's body and its name in DROP TRIGGER, and the call a
//! PostgreSQL trigger makes, `EXECUTE FUNCTION f()`.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::TriggerForEach;
use crate::lexer::{self, Token};
use crate::mysql_trigger::{MysqlTriggerBody, MysqlTriggerSet};
use crate::namespace::{PUBLIC, database_key};

impl Parser {
    /// After `TRIGGER` in a MySQL session: a trigger that calls no function
    /// is MySQL's, `name {BEFORE | AFTER} event ON t FOR EACH ROW body`, and
    /// the first word that is none of it, at `lead` where one is before
    /// `TRIGGER`, is a syntax error.
    pub(super) fn refuse_pg_trigger_clauses(&self, lead: Option<usize>) -> Result<(), ParseError> {
        if !self.mysql_dialect {
            return Ok(());
        }
        let rest = &self.tokens[self.pos..];
        let is = |t: &Token, w: &str| matches!(t, Token::Ident(s) if s.eq_ignore_ascii_case(w));
        let calls =
            |w: &[Token]| is(&w[0], "execute") && (is(&w[1], "function") || is(&w[1], "procedure"));
        if rest.windows(2).any(calls) {
            return Ok(());
        }
        let after_name = |at: usize| match rest.get(at + 1) {
            Some(Token::Dot) => at + 3,
            _ => at + 1,
        };
        let timing = after_name(0);
        let table = timing + 3;
        let each = after_name(table);
        let word = |at: usize, words: &[&str]| {
            (rest.get(at)).is_some_and(|t| words.iter().any(|w| is(t, w)))
        };
        let shape = [
            (timing, word(timing, &["before", "after"])),
            (
                timing + 1,
                matches!(rest.get(timing + 1), Some(Token::Insert))
                    || word(timing + 1, &["update", "delete"]),
            ),
            (timing + 2, matches!(rest.get(timing + 2), Some(Token::On))),
            (each, matches!(rest.get(each), Some(Token::For))),
            (each + 1, word(each + 1, &["each"])),
            (each + 2, word(each + 2, &["row"])),
            (each + 3, !word(each + 3, &["when"])),
        ];
        let wrong = shape.iter().find(|(_, right)| !right);
        match lead.or_else(|| wrong.map(|(at, _)| (self.pos + at).min(self.tokens.len() - 1))) {
            Some(at) => Err(self.err_at(at, "not a clause of MySQL's CREATE TRIGGER".into())),
            None => Ok(()),
        }
    }

    /// A MySQL session's body after `FOR EACH ROW`; `None` where the
    /// trigger is PostgreSQL's, `WHEN (…)` or `EXECUTE FUNCTION f()`.
    pub(super) fn mysql_trigger_body(
        &mut self,
        for_each: TriggerForEach,
    ) -> Result<Option<MysqlTriggerBody>, ParseError> {
        let rows = matches!(for_each, TriggerForEach::Row);
        if !self.mysql_dialect || !rows || self.at_word("when") || self.at_word("execute") {
            return Ok(None);
        }
        let start = self.pos;
        let sets = self.mysql_trigger_sets()?;
        let text = (self.src.as_ref())
            .and_then(|(text, offsets)| {
                let to = offsets.get(self.pos).copied().unwrap_or(text.len());
                let from = *offsets.get(start)?;
                Some(body_text(text.get(..from)?, text.get(from..to)?))
            })
            .map_or_else(String::new, String::from);
        Ok(Some(MysqlTriggerBody {
            definer: None,
            text,
            sets,
        }))
    }

    fn mysql_trigger_sets(&mut self) -> Result<Vec<MysqlTriggerSet>, ParseError> {
        let mut sets = Vec::new();
        if !matches!(self.peek(), Token::Begin) {
            self.mysql_trigger_set(&mut sets)?;
            return Ok(sets);
        }
        self.advance();
        while !self.at_word("end") {
            self.mysql_trigger_set(&mut sets)?;
            if !matches!(self.peek(), Token::Semicolon) {
                return Err(self.err(alloc::format!("expected ;, got {:?}", self.peek())));
            }
            self.advance();
        }
        self.advance();
        Ok(sets)
    }

    /// `SET NEW.c = value [, NEW.d := value …]`.
    fn mysql_trigger_set(&mut self, sets: &mut Vec<MysqlTriggerSet>) -> Result<(), ParseError> {
        if !self.at_word("set") {
            return Err(self.err(alloc::format!("expected SET, got {:?}", self.peek())));
        }
        self.advance();
        loop {
            let mut row = String::new();
            let mut column = self.mysql_trigger_word()?;
            if matches!(self.peek(), Token::Dot) {
                self.advance();
                row = core::mem::replace(&mut column, self.mysql_trigger_word()?);
            }
            if !matches!(self.peek(), Token::Eq | Token::ColonEq) {
                return Err(self.err(alloc::format!("expected =, got {:?}", self.peek())));
            }
            self.advance();
            let value = self.parse_expr(0)?;
            sets.push(MysqlTriggerSet { row, column, value });
            if !matches!(self.peek(), Token::Comma) {
                return Ok(());
            }
            self.advance();
        }
    }

    fn mysql_trigger_word(&mut self) -> Result<String, ParseError> {
        match self.peek().clone() {
            Token::Ident(s) | Token::QuotedIdent(s) => {
                self.advance();
                Ok(s)
            }
            other => Err(self.err(alloc::format!("expected identifier, got {other:?}"))),
        }
    }

    /// `EXECUTE {FUNCTION | PROCEDURE} name [()]`.
    pub(super) fn trigger_function(&mut self) -> Result<String, ParseError> {
        let exec = self.expect_ident_like()?;
        if !exec.eq_ignore_ascii_case("execute") {
            return Err(self.err(alloc::format!(
                "expected EXECUTE FUNCTION/PROCEDURE in CREATE TRIGGER, got {exec:?}"
            )));
        }
        let fn_or_proc = self.expect_ident_like()?;
        if !(fn_or_proc.eq_ignore_ascii_case("function")
            || fn_or_proc.eq_ignore_ascii_case("procedure"))
        {
            return Err(self.err(alloc::format!(
                "expected FUNCTION / PROCEDURE after EXECUTE, got {fn_or_proc:?}"
            )));
        }
        let function = self.expect_routine_name()?;
        // an empty argument list may follow
        if matches!(self.peek(), Token::LParen) {
            self.advance();
            if !matches!(self.peek(), Token::RParen) {
                return Err(self.err(alloc::format!(
                    "v7.12.4 trigger function calls take no args; got {:?}",
                    self.peek()
                )));
            }
            self.advance();
        }
        Ok(function)
    }

    /// A trigger's name, or the key of `db.name`.
    pub(super) fn mysql_trigger_name(&mut self) -> Result<String, ParseError> {
        let name = self.expect_one_ident()?;
        if !matches!(self.peek(), Token::Dot) {
            return Ok(name);
        }
        self.advance();
        Ok(database_key(&name, PUBLIC, &self.expect_one_ident()?))
    }

    /// The name after `DROP TRIGGER`.
    pub(super) fn dropped_trigger_name(&mut self) -> Result<String, ParseError> {
        if self.mysql_dialect {
            return self.mysql_trigger_name();
        }
        self.expect_ident_like()
    }

    /// The table after `DROP TRIGGER name`: `ON t`, or in a MySQL session
    /// none, which leaves the trigger to be found by its name.
    pub(super) fn dropped_trigger_table(&mut self, name: &str) -> Result<String, ParseError> {
        if !matches!(self.peek(), Token::On) {
            if self.mysql_dialect {
                return Ok(String::new());
            }
            return Err(self.err(alloc::format!(
                "expected ON <table> after DROP TRIGGER {name:?}, got {:?}",
                self.peek()
            )));
        }
        self.advance();
        self.expect_relation_name()
    }
}

/// `body` as MySQL keeps it, its last comments too, but for the `*/` that
/// ends a `/*!50003 … */` opened in `head`, as mysqldump writes a trigger.
fn body_text<'a>(head: &str, body: &'a str) -> &'a str {
    let body = body.trim_end();
    let mysql = lexer::Dialect {
        backslash_escapes: true,
        double_quoted_identifiers: false,
        speaks_mysql: true,
        older_release: false,
    };
    match body.strip_suffix("*/").filter(|_| head.contains("/*!")) {
        // a `*/` that ends a comment of the body's leaves the comment open without it
        Some(open) if lexer::tokenize_with(open, mysql).is_ok() => open.trim_end(),
        _ => body,
    }
}

/// The assignments of a MySQL trigger's stored body, read as `dialect` reads it.
pub fn parse_mysql_trigger_body(
    text: &str,
    dialect: lexer::Dialect,
) -> Result<Vec<MysqlTriggerSet>, ParseError> {
    let tokens = lexer::tokenize_with(text, dialect).map_err(|e| ParseError {
        message: alloc::format!("{e:?}"),
        token_pos: 0,
        body_pos: None,
    })?;
    let mut p = Parser::new_with_dialect(tokens, true);
    let sets = p.mysql_trigger_sets()?;
    p.expect_eof()?;
    Ok(sets)
}
