//! `ALTER {VIEW | MATERIALIZED VIEW | FUNCTION} <name> …` in a form SPG does
//! not perform. The object must still exist and only its owner may run the
//! statement, as on PostgreSQL, so the name is kept and the rest skipped.

use super::{ParseError, Parser};
use crate::ast::{AlterObjectKind, Statement};
use crate::lexer::Token;

impl Parser {
    /// After `ALTER <word>`. `None` for `ALTER MATERIALIZED VIEW ALL IN
    /// TABLESPACE …`, which names no one relation.
    pub(super) fn parse_alter_other(
        &mut self,
        word: &str,
    ) -> Result<Option<Statement>, ParseError> {
        let kind = match word {
            "view" => AlterObjectKind::View,
            "function" => AlterObjectKind::Function,
            _ => {
                self.expect_keyword_ident("view")?;
                AlterObjectKind::MaterializedView
            }
        };
        if matches!(self.peek(), Token::All) {
            return Ok(None);
        }
        let function = matches!(kind, AlterObjectKind::Function);
        let if_exists = !function && self.parse_if_exists();
        let name = if function {
            self.expect_routine_name()?
        } else {
            self.expect_relation_name()?
        };
        let args = if function && matches!(self.peek(), Token::LParen) {
            Some(self.parse_function_signature_types()?)
        } else {
            None
        };
        self.consume_until_statement_boundary();
        Ok(Some(Statement::AlterObjectOther {
            kind,
            name,
            args,
            if_exists,
        }))
    }
}
