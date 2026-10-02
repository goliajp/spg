//! Who row-level security policies do not bind, and what `row_security =
//! off` does for everyone else.

use alloc::borrow::Cow;
use alloc::format;

use crate::{Engine, EngineError};

impl Engine {
    /// A superuser, or a current role with BYPASSRLS. The attribute is the
    /// role's own; membership in a role that has it does not count.
    pub(crate) fn bypasses_rls(&self) -> bool {
        self.is_superuser()
            || self
                .effective_users()
                .get(self.current_role())
                .is_some_and(|r| r.flags.bypassrls)
    }

    /// With `row_security` off, a query the policies of `table` would
    /// filter is refused rather than run unfiltered.
    pub(crate) fn refuse_unfiltered(&self, table: &str) -> Result<(), EngineError> {
        let off = self.session_param("row_security").is_some_and(|v| {
            ["off", "false", "no", "0"]
                .iter()
                .any(|w| v.eq_ignore_ascii_case(w))
        });
        if !off {
            return Ok(());
        }
        Err(EngineError::Raised {
            sqlstate: Cow::Borrowed("42501"),
            message: format!(
                "query would be affected by row-level security policy for table \"{}\"",
                spg_sql::namespace::bare_of(table)
            ),
        })
    }
}
