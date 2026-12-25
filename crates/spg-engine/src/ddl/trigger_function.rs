//! Which function `CREATE TRIGGER` binds a trigger to.

use alloc::borrow::Cow;
use alloc::string::String;

use crate::{Engine, EngineError};

fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    }
}

impl Engine {
    /// The stored name of the trigger function `written` reaches: the first
    /// one without arguments on the search path, which the role may execute
    /// and which returns `trigger`; the refusals in PostgreSQL's order.
    pub(crate) fn trigger_function_name(&self, written: &str) -> Result<String, EngineError> {
        let shown = spg_sql::namespace::display_key(written);
        let key = self.routine_key(written, Some(&[]))?;
        let Some(def) = key.and_then(|k| self.active_catalog().function_by_key(&k)) else {
            let message = alloc::format!("function {shown}() does not exist");
            return Err(raised("42883", message));
        };
        let roles = self.effective_users().effective_roles(self.current_role());
        if !self.is_superuser()
            && crate::acl::function_privs(def, &roles) & spg_storage::priv_bits::EXECUTE == 0
        {
            let message = alloc::format!("permission denied for function {shown}");
            return Err(raised("42501", message));
        }
        if !def.returns.trim().eq_ignore_ascii_case("trigger") {
            let message = alloc::format!("function {shown} must return type trigger");
            return Err(raised("42P17", message));
        }
        Ok(def.name.clone())
    }
}
