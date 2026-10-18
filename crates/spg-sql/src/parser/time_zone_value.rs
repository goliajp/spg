//! The value of `SET [LOCAL|SESSION] TIME ZONE`, after `ZONE`.

use alloc::format;

use super::{ParseError, Parser};
use crate::ast::SetValue;
use crate::lexer::Token;

impl Parser {
    /// LOCAL and DEFAULT mean the default; `INTERVAL '…' [qualifier]` is
    /// left to the engine to read, and to quote back in an error.
    pub(super) fn parse_time_zone_value(&mut self) -> Result<SetValue, ParseError> {
        Ok(match self.peek().clone() {
            Token::Ident(s)
                if s.eq_ignore_ascii_case("local") || s.eq_ignore_ascii_case("default") =>
            {
                self.advance();
                SetValue::Default
            }
            Token::Default => {
                self.advance();
                SetValue::Default
            }
            Token::Interval => {
                self.advance();
                let Token::String(text) = self.advance() else {
                    return Err(self.err("expected a string after INTERVAL".into()));
                };
                while matches!(self.peek(), Token::To)
                    || matches!(self.peek(), Token::Ident(w) if matches!(
                        w.to_ascii_lowercase().as_str(),
                        "year" | "month" | "day" | "hour" | "minute" | "second"
                    ))
                {
                    self.advance();
                }
                SetValue::String(format!("INTERVAL '{text}'"))
            }
            _ => self.parse_set_value()?,
        })
    }
}
