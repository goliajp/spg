//! What follows the word `interval` in a type: `(p)`, or fields
//! (`HOUR TO MINUTE`) with a `(p)` after a last field of SECOND.

use alloc::format;

use super::{ParseError, Parser};
use crate::interval_typmod::{Field, IntervalFields, IntervalTypmod};
use crate::lexer::Token;

impl Parser {
    /// The qualifier of an interval literal, its precision above 6 warned of at once.
    pub(super) fn parse_noted_interval_qualifier(&mut self) -> Result<IntervalTypmod, ParseError> {
        self.timestamp_over = None;
        let typmod = self.parse_interval_qualifier()?;
        self.note_precision_over();
        Ok(typmod)
    }

    pub(super) fn parse_interval_qualifier(&mut self) -> Result<IntervalTypmod, ParseError> {
        let mut typmod = IntervalTypmod {
            fields: None,
            precision: self.interval_precision(),
        };
        let Some(first) = self.interval_field() else {
            return Ok(typmod);
        };
        self.advance();
        let last = if matches!(self.peek(), Token::To) {
            self.advance();
            let Some(last) = self.interval_field() else {
                return Err(self.err(format!("syntax error at or near {:?}", self.peek())));
            };
            self.advance();
            Some(last)
        } else {
            None
        };
        let Some(fields) = IntervalFields::of(first, last) else {
            return Err(self.err(alloc::string::String::from(
                "syntax error at or near \"to\"",
            )));
        };
        if fields.last() == Field::Second && typmod.precision.is_none() {
            typmod.precision = self.interval_precision();
        }
        typmod.fields = Some(fields);
        Ok(typmod)
    }

    fn interval_field(&self) -> Option<Field> {
        match self.peek() {
            Token::Ident(w) => Field::named(w),
            _ => None,
        }
    }

    /// A `(p)` here, capped at 6 as PostgreSQL caps it, with its warning noted.
    fn interval_precision(&mut self) -> Option<u8> {
        let is_size = matches!(self.peek(), Token::LParen)
            && matches!(self.tokens.get(self.pos + 1), Some(Token::Integer(_)));
        if is_size {
            self.take_precision_typmod(None, "INTERVAL")
                .map(|p| p.min(6))
        } else {
            None
        }
    }
}
