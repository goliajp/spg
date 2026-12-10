//! A FROM name given twice in a routine's body, which PostgreSQL refuses
//! where the body's statement is analysed: an SQL body when it is created
//! (or called, when it was created without the check), and each statement
//! of an SQL or PL/pgSQL body, and a DO block, as it runs.

use spg_sql::ast::{Expr, SelectStatement, Statement};

use crate::EngineError;
use crate::eval::EvalError;

/// A refusal of a body's statement: its tokens are the body's, not those of
/// the statement the client sent, so a missing relation carries none.
fn in_body(mut e: spg_sql::parser::ParseError) -> EngineError {
    e.token_pos = usize::MAX;
    EngineError::Parse(e)
}

impl crate::Engine {
    /// [`Self::refuse_duplicate_names`] for a statement of a routine's body.
    pub(crate) fn refuse_duplicate_names_in_body(
        &self,
        stmt: &Statement,
    ) -> Result<(), EngineError> {
        (self.walk_for_duplicate_names(|w| w.statement(stmt)))
            .map(drop)
            .map_err(in_body)
    }

    /// [`Self::refuse_duplicate_names_in_body`] for a body that is one query.
    pub(crate) fn refuse_duplicate_names_in_query(
        &self,
        q: &SelectStatement,
    ) -> Result<(), EngineError> {
        (self.walk_for_duplicate_names(|w| w.select(q)))
            .map(drop)
            .map_err(in_body)
    }

    /// [`Self::refuse_duplicate_names_in_body`] for a body that is one
    /// expression, the queries inside it; `e` back when it passes.
    pub(crate) fn refuse_duplicate_names_in_expr(&self, e: Expr) -> Result<Expr, EvalError> {
        match self.walk_for_duplicate_names(|w| w.exprs([&e])) {
            Ok(_) => Ok(e),
            Err(p) => Err(crate::plpgsql::errors::engine_to_eval(in_body(p))),
        }
    }
}
