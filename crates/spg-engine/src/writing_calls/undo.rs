//! A SELECT that writes after all is undone whole when it fails, as an
//! INSERT is: a data-modifying WITH query, or a call that writes, ran
//! before the error.

use spg_sql::ast::Statement;

use crate::Engine;

impl Engine {
    /// Whether `stmt` is a SELECT that may write.
    pub(crate) fn select_may_write(&self, stmt: &Statement) -> bool {
        let Statement::Select(s) = stmt else {
            return false;
        };
        s.ctes.iter().any(|c| c.body.is_modifying()) || self.calls_changing_function(s)
    }
}
