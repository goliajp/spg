//! The attribute and parameter clauses of `CREATE FUNCTION` and `ALTER
//! FUNCTION`, read as a list of actions. PostgreSQL accepts them in any
//! order, on either side of a CREATE's body.

use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{FunctionParallel, FunctionVolatility, RoutineAction};
use crate::lexer::Token;

impl Parser {
    /// Every clause from here that is one, consumed; none consumes nothing.
    pub(super) fn parse_routine_actions(&mut self) -> Result<Vec<RoutineAction>, ParseError> {
        let mut out = Vec::new();
        while let Some(action) = self.parse_routine_action()? {
            out.push(action);
        }
        Ok(out)
    }

    fn parse_routine_action(&mut self) -> Result<Option<RoutineAction>, ParseError> {
        let word = |p: &Self, i: usize| match p.tokens.get(i) {
            Some(Token::Ident(w) | Token::QuotedIdent(w)) => Some(w.to_ascii_lowercase()),
            Some(Token::Null) => Some(alloc::string::String::from("null")),
            Some(Token::On) => Some(alloc::string::String::from("on")),
            Some(Token::Not) => Some(alloc::string::String::from("not")),
            _ => None,
        };
        let at = self.pos;
        let words = |n: usize| -> Vec<Option<alloc::string::String>> {
            (0..n).map(|k| word(self, at + k)).collect()
        };
        let is = |w: &[Option<alloc::string::String>], want: &[&str]| {
            w.len() >= want.len() && want.iter().zip(w).all(|(a, b)| b.as_deref() == Some(*a))
        };
        let w = words(5);
        let (action, len) = match w[0].as_deref() {
            Some("immutable") => (RoutineAction::Volatility(FunctionVolatility::Immutable), 1),
            Some("stable") => (RoutineAction::Volatility(FunctionVolatility::Stable), 1),
            Some("volatile") => (RoutineAction::Volatility(FunctionVolatility::Volatile), 1),
            Some("strict") => (RoutineAction::Strict(true), 1),
            Some("leakproof") => (RoutineAction::Leakproof(true), 1),
            Some("not") if is(&w, &["not", "leakproof"]) => (RoutineAction::Leakproof(false), 2),
            Some("returns") if is(&w, &["returns", "null", "on", "null", "input"]) => {
                (RoutineAction::Strict(true), 5)
            }
            Some("called") if is(&w, &["called", "on", "null", "input"]) => {
                (RoutineAction::Strict(false), 4)
            }
            Some("external") if is(&w, &["external", "security", "definer"]) => {
                (RoutineAction::SecurityDefiner(true), 3)
            }
            Some("external") if is(&w, &["external", "security", "invoker"]) => {
                (RoutineAction::SecurityDefiner(false), 3)
            }
            Some("security") if is(&w, &["security", "definer"]) => {
                (RoutineAction::SecurityDefiner(true), 2)
            }
            Some("security") if is(&w, &["security", "invoker"]) => {
                (RoutineAction::SecurityDefiner(false), 2)
            }
            Some("parallel") => {
                let level = match w[1].as_deref() {
                    Some("safe") => FunctionParallel::Safe,
                    Some("restricted") => FunctionParallel::Restricted,
                    Some("unsafe") => FunctionParallel::Unsafe,
                    _ => return Ok(None),
                };
                (RoutineAction::Parallel(level), 2)
            }
            Some(k @ ("cost" | "rows")) => {
                let Some(n) = self.peek_number_at(at + 1) else {
                    return Ok(None);
                };
                let a = if k == "cost" {
                    RoutineAction::Cost(n)
                } else {
                    RoutineAction::Rows(n)
                };
                (a, 2)
            }
            Some("set") => {
                self.advance();
                return self.parse_routine_set().map(Some);
            }
            Some("reset") => {
                self.advance();
                if matches!(self.peek(), Token::All) {
                    self.advance();
                    return Ok(Some(RoutineAction::ResetAll));
                }
                return Ok(Some(RoutineAction::Set(self.expect_ident_like()?, None)));
            }
            _ => return Ok(None),
        };
        self.pos += len;
        Ok(Some(action))
    }

    /// After `SET`: `p {= | TO} v[, v…]`, `p TO DEFAULT`, `p FROM CURRENT`.
    fn parse_routine_set(&mut self) -> Result<RoutineAction, ParseError> {
        let param = self.expect_ident_like()?;
        if matches!(self.peek(), Token::From) {
            self.advance();
            self.expect_keyword_ident("current")?;
            return Ok(RoutineAction::SetFromCurrent(param));
        }
        if matches!(self.peek(), Token::Eq | Token::To) || self.peek_keyword_ident("to") {
            self.advance();
        } else {
            return Err(self.err(alloc::format!("expected = or TO after SET {param}")));
        }
        let value = match self.parse_set_list(&param)? {
            crate::ast::SetValue::Default => None,
            v => Some(super::set_list::text(&v)),
        };
        Ok(RoutineAction::Set(param, value))
    }

    /// The numeric literal at `idx`, if there is one.
    fn peek_number_at(&self, idx: usize) -> Option<f64> {
        match self.tokens.get(idx)? {
            Token::Integer(n) => Some(*n as f64),
            Token::Float(f) => Some(*f),
            Token::Numeric(t) => t.parse::<f64>().ok(),
            _ => None,
        }
    }
}
