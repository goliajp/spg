//! `DROP {FUNCTION | PROCEDURE | ROUTINE}`'s name list.

use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{RoutineKind, Statement};
use crate::lexer::Token;

impl Parser {
    /// `[IF EXISTS] name [(types)] [, …] [CASCADE | RESTRICT]`, after the
    /// keyword.
    pub(super) fn parse_drop_routines(
        &mut self,
        kind: RoutineKind,
    ) -> Result<Statement, ParseError> {
        let if_exists = self.consume_if_exists();
        let mut items = Vec::new();
        loop {
            let name = self.expect_ident_like()?;
            // v7.39 (read01 round 62) — the argument list
            // identifies WHICH overload to drop. `DROP
            // FUNCTION f` (no list) is legal when the name is
            // unambiguous; the engine enforces that.
            let args = if matches!(self.peek(), Token::LParen) {
                Some(self.parse_function_signature_types()?)
            } else {
                None
            };
            items.push((name, args));
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
        }
        // v7.39 (round 621) — the `CASCADE` / `RESTRICT`
        // trailer, which `DROP TABLE` and `DROP INDEX` have
        // accepted since v7.14 and this one refused outright.
        // pg_dump writes it, so refusing was a parse error in
        // the middle of a restore. SPG drops the function
        // either way — it tracks no dependents to cascade to —
        // which is the same reading the other two give it.
        self.consume_drop_behaviour();
        Ok(Statement::DropFunction {
            kind,
            items,
            if_exists,
        })
    }
}
