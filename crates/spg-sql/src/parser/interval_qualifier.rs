//! What follows the word `interval` in a type: `(p)`, or fields
//! (`HOUR TO MINUTE`) with a `(p)` after a last field of SECOND.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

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

    /// The `(range [, precision])` PostgreSQL 18.6 reads after `pg_catalog.interval` or a
    /// quoted `"interval"`, which are not the keyword: the first number is the packed field mask
    /// (6 is `YEAR TO MONTH`, 32767 every field), not a precision. Consumed when the next tokens
    /// are one, with the type name; `at` is where the type name starts, which a refusal points
    /// at.
    pub(super) fn generic_interval_typmod(
        &mut self,
        at: usize,
    ) -> Result<Option<IntervalTypmod>, ParseError> {
        let Some((numbers, width)) = self.typmod_numbers(self.pos + 1) else {
            return Ok(None);
        };
        // the name and its modifier, skipped together: the name is still read as written
        self.pos += 1 + width;
        let refuse = |message: String| ParseError {
            message,
            token_pos: at,
            body_pos: None,
        };
        let invalid = || refuse(String::from("invalid INTERVAL type modifier"));
        let (range, precision) = match numbers[..] {
            [range] => (range, None),
            [range, precision] => (range, Some(precision)),
            _ => return Err(invalid()),
        };
        let fields = match u32::try_from(range).ok().filter(|&r| r <= 0x7FFF) {
            Some(0x7FFF) => None,
            Some(r) => Some(IntervalFields::from_mask(r).ok_or_else(invalid)?),
            None => return Err(invalid()),
        };
        let precision = match precision {
            None => None,
            Some(p) if p < 0 => {
                return Err(refuse(format!(
                    "INTERVAL({p}) precision must not be negative"
                )));
            }
            Some(p) if p > 6 => {
                (self.notices).push(format!(
                    "INTERVAL({p}) precision reduced to maximum allowed, 6"
                ));
                Some(6)
            }
            Some(p) => u8::try_from(p).ok(),
        };
        Ok(Some(IntervalTypmod { fields, precision }))
    }

    /// `( n [, n] … )` of signed integers at token `from`, and how many tokens it spans.
    pub(super) fn typmod_numbers(&self, from: usize) -> Option<(Vec<i64>, usize)> {
        let mut i = from;
        if !matches!(self.tokens.get(i), Some(Token::LParen)) {
            return None;
        }
        i += 1;
        let mut numbers = Vec::new();
        loop {
            let neg = matches!(self.tokens.get(i), Some(Token::Minus));
            i += usize::from(neg);
            let Some(Token::Integer(n)) = self.tokens.get(i) else {
                return None;
            };
            numbers.push(if neg { -*n } else { *n });
            i += 1;
            match self.tokens.get(i) {
                Some(Token::Comma) => i += 1,
                Some(Token::RParen) => return Some((numbers, i + 1 - from)),
                _ => return None,
            }
        }
    }
}
