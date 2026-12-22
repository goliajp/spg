//! `ALTER COLUMN … SET DEFAULT`, a table's or a view's: the default fitted
//! to the column as CREATE TABLE fits one, refused with no position.

use spg_sql::ast::Expr;
use spg_storage::ColumnSchema;

use crate::{Engine, EngineError};

impl Engine {
    /// [`Self::fit_default`] for `ALTER COLUMN … SET DEFAULT`, answering
    /// the default as written, which is what the catalog shows.
    pub(crate) fn fit_set_default(
        &self,
        tbl: &str,
        column: &str,
        e: &mut Expr,
    ) -> Result<Expr, EngineError> {
        let cat = self.active_catalog();
        let col = cat.get(tbl).and_then(|t| {
            t.schema()
                .columns
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(column))
        });
        let Some(col) = col.cloned() else {
            return Ok(e.clone());
        };
        self.fit_altered_default(&col, e)
    }

    /// The same for a column `col` already found, a view's included. The
    /// refusal points nowhere in the text, as PostgreSQL's does here.
    pub(crate) fn fit_altered_default(
        &self,
        col: &ColumnSchema,
        e: &mut Expr,
    ) -> Result<Expr, EngineError> {
        self.fold_relative_default(e, col.ty)?;
        let written = e.clone();
        if let Err(err) = self.fit_default(col, e) {
            // a release before 9.2.0 left it to the row that took it
            if crate::replay_mode::older_release() {
                e.clone_from(&written);
                return Ok(written);
            }
            let (sqlstate, message) = crate::sqlstate::error_to_wire(&err);
            return Err(EngineError::Raised { sqlstate, message });
        }
        Ok(written)
    }
}
