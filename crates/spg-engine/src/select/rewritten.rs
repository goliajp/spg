//! The forms a SELECT is run in place of, each one run from the start.

use alloc::boxed::Box;

use spg_sql::ast::SelectStatement;

use crate::{CancelToken, Engine, EngineError};

impl Engine {
    /// `stmt` with its row counts evaluated, a wildcard beside an aggregate
    /// as the columns it names (`SELECT *, count(*) … GROUP BY <all>`), or
    /// grouped by a subquery's aggregates; `None` when it runs as it is.
    /// Boxed and out of line: a nested statement recurses through the caller.
    #[inline(never)]
    pub(super) fn rewritten(
        &self,
        stmt: &SelectStatement,
        cancel: CancelToken<'_>,
        as_role: Option<&str>,
    ) -> Result<Option<Box<SelectStatement>>, EngineError> {
        if let Some(counted) = self.own_counts_resolved(stmt, cancel, as_role)? {
            return Ok(Some(counted));
        }
        let expanded = (self.expand_aggregate_wildcard(stmt))
            .or_else(|| self.row_fields_expanded(stmt))
            .or_else(|| {
                crate::aggregate::outer_aggregates::grouped_by_subquery(stmt, self.scope_names())
            });
        Ok(expanded.map(Box::new))
    }
}
