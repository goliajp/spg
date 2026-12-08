//! A partial index's predicate and a policy's USING and WITH CHECK are
//! analysed when they are created, whether or not the table has rows: a
//! name they cannot resolve, a literal its column's type cannot read, an
//! operator no types match, a condition that is not boolean. A column's
//! constant default is computed when it is declared, except where one of its
//! operators fails, which each INSERT using it reports (matches PG18
//! behavior).

use spg_sql::ast::{CreateIndexStatement, Expr};
use spg_storage::ColumnSchema;

use crate::{Engine, EngineError};

impl Engine {
    pub(super) fn check_index_predicate(
        &self,
        stmt: &CreateIndexStatement,
    ) -> Result<(), EngineError> {
        // a logged index committed under a build that did not analyse it
        let Some(pred) = stmt
            .partial_predicate
            .as_ref()
            .filter(|_| !crate::replay_mode::active())
        else {
            return Ok(());
        };
        let cat = self.active_catalog();
        let Some(t) = cat.get_written(&stmt.table, stmt.table_qualified) else {
            return Ok(());
        };
        let cols = &t.schema().columns;
        self.check_expr_names(pred, cols, crate::expr_names::Place::Row)?;
        self.check_qual(pred, cols, "WHERE")
    }

    /// A policy's USING or WITH CHECK over table `key`, its names already
    /// checked.
    pub(super) fn check_policy_qual(&self, key: &str, e: &Expr) -> Result<(), EngineError> {
        if crate::replay_mode::active() {
            return Ok(());
        }
        match self.active_catalog().get(key) {
            Some(t) => self.check_qual(e, &t.schema().columns, "POLICY"),
            None => Ok(()),
        }
    }

    fn check_qual(
        &self,
        e: &Expr,
        cols: &[ColumnSchema],
        clause: &'static str,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        crate::operand_types::check_stored(e, cols, cat, self.sess().speaks_mysql)?;
        crate::operand_types::boolean(clause, e, cols, cat)
    }
}
