//! A routine's name, and `DROP {FUNCTION | PROCEDURE | ROUTINE}`'s name
//! list.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{RoutineKind, Statement};
use crate::lexer::Token;

impl Parser {
    /// A routine's name as the client wrote it: `schema\0name` when a
    /// schema was written — `public` included, which the engine must not
    /// mistake for a bare name the search path resolves — else bare. A
    /// MySQL qualifier names a database, which SPG does not scope by.
    pub(super) fn expect_routine_name(&mut self) -> Result<String, ParseError> {
        let first = self.expect_one_ident()?;
        if !matches!(self.peek(), Token::Dot) {
            return Ok(first);
        }
        self.advance();
        let name = self.expect_one_ident()?;
        if self.mysql_dialect {
            return Ok(name);
        }
        Ok(alloc::format!("{first}{}{name}", crate::namespace::SEP))
    }

    /// `[IF EXISTS] name [(types)] [, …] [CASCADE | RESTRICT]`, after the
    /// keyword.
    pub(super) fn parse_drop_routines(
        &mut self,
        kind: RoutineKind,
    ) -> Result<Statement, ParseError> {
        let if_exists = self.consume_if_exists();
        let mut items = Vec::new();
        loop {
            let name = self.expect_routine_name()?;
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
