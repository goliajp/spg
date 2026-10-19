//! CREATE TRIGGER's `REFERENCING { OLD | NEW } { TABLE | ROW } [AS] name …`.

use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::TriggerTransition;
use crate::lexer::Token;

impl Parser {
    /// The `REFERENCING` items, none when the clause is absent.
    pub(super) fn parse_trigger_referencing(
        &mut self,
    ) -> Result<Vec<TriggerTransition>, ParseError> {
        let word =
            |p: &Self, w: &str| matches!(p.peek(), Token::Ident(s) if s.eq_ignore_ascii_case(w));
        let mut out = Vec::new();
        if !word(self, "referencing") {
            return Ok(out);
        }
        self.advance();
        while word(self, "old") || word(self, "new") {
            let old = word(self, "old");
            self.advance();
            let table = matches!(self.peek(), Token::Table);
            if !table && !word(self, "row") {
                return Err(self.err("expected TABLE or ROW in REFERENCING".into()));
            }
            self.advance();
            if matches!(self.peek(), Token::As) {
                self.advance();
            }
            let name = self.expect_ident_like()?;
            out.push(TriggerTransition { old, table, name });
        }
        if out.is_empty() {
            return Err(self.err("expected OLD or NEW after REFERENCING".into()));
        }
        Ok(out)
    }
}
