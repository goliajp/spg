//! An INSERT's scalar subqueries, resolved before its row walk.

use spg_sql::ast::InsertStatement;

use crate::{CancelToken, Engine, EngineError};

impl Engine {
    /// An INSERT's scalar subqueries in VALUES and ON CONFLICT, as values
    /// before the row walk, as UPDATE and DELETE resolve theirs.
    pub(crate) fn resolve_insert_subqueries(
        &mut self,
        s: &mut InsertStatement,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        for e in s.rows.iter_mut().flatten() {
            self.resolve_expr_subqueries(e, cancel)?;
        }
        if let Some(clause) = &mut s.on_conflict
            && let spg_sql::ast::OnConflictAction::Update {
                assignments,
                where_,
            } = &mut clause.action
        {
            for e in assignments
                .iter_mut()
                .map(|(_, e)| e)
                .chain(where_.as_mut())
            {
                self.resolve_expr_subqueries(e, cancel)?;
            }
        }
        Ok(())
    }
}
