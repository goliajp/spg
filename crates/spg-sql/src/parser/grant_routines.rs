//! `GRANT | REVOKE … ON {FUNCTION | PROCEDURE | ROUTINE} f(types), …`: the
//! word is the kind each name must be, and a signature, when written,
//! picks the overload.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ParseError, Parser, finish_grant};
use crate::ast::{GrantObject, GrantPriv, GrantStatement, RoutineKind, Statement};
use crate::lexer::Token;

/// The kind a GRANT's object word names, if it names routines.
pub(super) fn routine_kind(word: &str) -> Option<RoutineKind> {
    match word {
        "function" => Some(RoutineKind::Function),
        "procedure" => Some(RoutineKind::Procedure),
        "routine" => Some(RoutineKind::Routine),
        _ => None,
    }
}

impl Parser {
    /// At the kind word, after `ON`.
    pub(super) fn parse_grant_routines(
        &mut self,
        kind: RoutineKind,
        privileges: Vec<GrantPriv>,
        grant: bool,
        grant_option: bool,
    ) -> Result<Statement, ParseError> {
        self.advance();
        let mut names: Vec<(String, Option<Vec<String>>)> = Vec::new();
        loop {
            let name = self.expect_routine_name()?;
            let sig = match self.peek() {
                Token::LParen => Some(self.parse_function_signature_types()?),
                _ => None,
            };
            names.push((name, sig));
            if !matches!(self.peek(), Token::Comma) {
                break;
            }
            self.advance();
        }
        let (grantees, grant_option) = self.grant_tail(grant, grant_option)?;
        let object = GrantObject::Functions { kind, names };
        Ok(finish_grant(
            grant,
            GrantStatement {
                privileges,
                object,
                grantees,
                grant_option,
            },
        ))
    }
}
