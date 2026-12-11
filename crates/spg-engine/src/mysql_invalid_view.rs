//! A MySQL view whose body names a table that is gone. MySQL drops a table
//! whatever views read it; reading such a view then answers 1356 in MySQL
//! 9.7's words, naming the view and its database
//! (`View 'pa.v1' references invalid table(s) or column(s) or function(s) or
//! definer/invoker of view lack rights to use them`), not the missing table.

use crate::{Engine, EngineError};

impl Engine {
    /// `e`, raised running the body of the view keyed `view`, as MySQL
    /// reports it: a missing relation is the view's fault.
    pub(crate) fn invalid_view_body(&self, e: EngineError, view: Option<&str>) -> EngineError {
        let Some(view) = view.filter(|_| self.sess().speaks_mysql) else {
            return e;
        };
        let (state, _) = crate::sqlstate::error_to_wire(&e);
        if state != "42P01" {
            return e;
        }
        let name = spg_sql::namespace::relname(view);
        // a key without a database is a view of the session's own
        let db = match spg_sql::namespace::database_of(view).filter(|d| !d.is_empty()) {
            Some(db) => alloc::string::String::from(db),
            None => self.mysql_schema_name(),
        };
        let qualified = alloc::format!("{db}.{name}");
        EngineError::Unsupported(alloc::format!(
            "View '{qualified}' references invalid table(s) or column(s) or function(s) or \
             definer/invoker of view lack rights to use them"
        ))
    }
}
