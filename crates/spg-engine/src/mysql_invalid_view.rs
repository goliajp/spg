//! A MySQL view whose body names a table or column that is gone. MySQL drops
//! a table or column whatever views read it; reading or writing through such
//! a view then answers 1356 in MySQL 9.7's words, naming the view the
//! statement named and its database
//! (`View 'pa.v1' references invalid table(s) or column(s) or function(s) or
//! definer/invoker of view lack rights to use them`), not the missing table.

use crate::{Engine, EngineError};

mod body_names;

const INVALID_TAIL: &str = "' references invalid table(s) or column(s) or function(s) or \
                            definer/invoker of view lack rights to use them";

fn is_invalid_view(e: &EngineError) -> bool {
    matches!(e, EngineError::Unsupported(m) if m.starts_with("View '") && m.ends_with(INVALID_TAIL))
}

/// The SELECT validator's MySQL words for a column that is not there
/// (`Unknown column 'b' in 'field list'`), which carry no SQLSTATE of their own.
fn mysql_unknown_column(e: &EngineError) -> bool {
    use crate::eval::EvalError::TypeMismatch;
    matches!(e, EngineError::Eval(TypeMismatch { detail }) if detail.starts_with("Unknown column '"))
}

impl Engine {
    /// `e`, raised running the body of the view keyed `view`, as MySQL
    /// reports it: a missing relation or column is the view's fault, and a
    /// view over an invalid view is itself named, so the outermost one is.
    pub(crate) fn invalid_view_body(&self, e: EngineError, view: Option<&str>) -> EngineError {
        let Some(view) = view.filter(|_| self.sess().speaks_mysql) else {
            return e;
        };
        let (state, _) = crate::sqlstate::error_to_wire(&e);
        let missing = matches!(&*state, "42P01" | "42703") || mysql_unknown_column(&e);
        if !missing && !is_invalid_view(&e) {
            return e;
        }
        self.invalid_view_error(view)
    }

    /// 1356 for the view keyed `view`, named in its own database.
    fn invalid_view_error(&self, view: &str) -> EngineError {
        let name = spg_sql::namespace::relname(view);
        // a key without a database is a view of the session's own
        let db = match spg_sql::namespace::database_of(view).filter(|d| !d.is_empty()) {
            Some(db) => alloc::string::String::from(db),
            None => self.mysql_schema_name(),
        };
        EngineError::Unsupported(alloc::format!("View '{db}.{name}{INVALID_TAIL}"))
    }

    /// A MySQL write through the view `target` is refused with 1356 when the
    /// catalog shows its body names something gone; MySQL opens the view
    /// before it writes anything.
    pub(crate) fn refuse_write_through_invalid_view(
        &self,
        target: &str,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let Some(key) = cat.view(target).filter(|_| self.sess().speaks_mysql) else {
            return Ok(());
        };
        if body_names::invalid(cat, &key.name, &mut alloc::vec::Vec::new()) {
            return Err(self.invalid_view_error(&key.name));
        }
        Ok(())
    }
}
