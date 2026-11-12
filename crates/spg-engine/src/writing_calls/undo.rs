//! A SELECT that writes after all is undone whole when it fails, as an
//! INSERT is: a data-modifying WITH query, or a call that writes, ran
//! before the error.

use spg_sql::ast::Statement;

use super::changes_state;
use crate::Engine;

impl Engine {
    /// Whether `stmt` is a SELECT that may write.
    pub(crate) fn select_may_write(&self, stmt: &Statement) -> bool {
        let Statement::Select(s) = stmt else {
            return false;
        };
        s.ctes.iter().any(|c| c.body.is_modifying()) || self.calls_changing_function(s)
    }

    /// Whether `s` calls a function [`changes_state`] says may change it: a
    /// read streams its rows before it evaluates them, too late to write.
    pub(crate) fn read_calls_changing_function(&self, s: &spg_sql::ast::SelectStatement) -> bool {
        !crate::stmt_sequences::open() && self.calls_changing_function(s)
    }

    /// Whether `s` calls a function [`changes_state`] says may change it.
    pub(crate) fn calls_changing_function(&self, s: &spg_sql::ast::SelectStatement) -> bool {
        let cat = self.active_catalog();
        if cat.functions().is_empty() {
            return false;
        }
        let Ok(tokens) = spg_sql::lexer::tokenize(&alloc::string::ToString::to_string(s)) else {
            return false;
        };
        tokens.windows(2).any(|w| match w {
            [
                spg_sql::lexer::Token::Ident(f),
                spg_sql::lexer::Token::LParen,
            ] => cat
                .functions_on_path(f)
                .iter()
                .any(|d| changes_state(cat, d)),
            _ => false,
        })
    }
}
