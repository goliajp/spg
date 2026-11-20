//! Who row-level security policies do not bind, and what `row_security =
//! off` does for everyone else.

use alloc::borrow::Cow;
use alloc::format;

use crate::{Engine, EngineError};

impl Engine {
    /// A superuser, or a current role with BYPASSRLS. The attribute is the
    /// role's own; membership in a role that has it does not count.
    pub(crate) fn bypasses_rls(&self) -> bool {
        let superuser = match self.view_body_owner() {
            Some(owner) => self.role_is_superuser(owner),
            None => self.is_superuser(),
        };
        superuser
            || self
                .effective_users()
                .get(self.rls_role())
                .is_some_and(|r| r.flags.bypassrls)
    }

    /// The owner of the view whose body this session reads, if it is one.
    pub(crate) fn view_body_owner(&self) -> Option<&str> {
        self.sess()
            .session_params
            .get(crate::session::VIEW_OWNER_KEY)
            .map(alloc::string::String::as_str)
    }

    /// The role row security is judged for: a view's owner in its body.
    fn rls_role(&self) -> &str {
        self.view_body_owner()
            .unwrap_or_else(|| self.current_role())
    }

    /// Whether the policies of the table `schema` describes bind this
    /// session. They do not bind one that bypasses RLS, nor the table's owner
    /// or a role holding its privileges, unless the table FORCEs them.
    pub(crate) fn rls_binds(&self, schema: &spg_storage::TableSchema) -> bool {
        if !schema.row_security || self.bypasses_rls() {
            return false;
        }
        let owner = self.table_owner(schema);
        schema.force_row_security
            || !self
                .world
                .users
                .effective_roles(self.rls_role())
                .iter()
                .any(|r| r.eq_ignore_ascii_case(owner))
    }

    /// With `row_security` off, a query the policies of `table` would
    /// filter is refused rather than run unfiltered.
    pub(crate) fn refuse_unfiltered(
        &self,
        table: &str,
        schema: &spg_storage::TableSchema,
    ) -> Result<(), EngineError> {
        let off = self.session_param("row_security").is_some_and(|v| {
            ["off", "false", "no", "0"]
                .iter()
                .any(|w| v.eq_ignore_ascii_case(w))
        });
        if !off {
            return Ok(());
        }
        // the owner is bound only by FORCE, which PostgreSQL points it at
        let owner = self.table_owner(schema);
        let hint = if self
            .world
            .users
            .effective_roles(self.rls_role())
            .iter()
            .any(|r| r.eq_ignore_ascii_case(owner))
        {
            "\nHINT:  To disable the policy for the table's owner, use ALTER TABLE NO FORCE ROW LEVEL SECURITY."
        } else {
            ""
        };
        Err(EngineError::Raised {
            sqlstate: Cow::Borrowed("42501"),
            message: format!(
                "query would be affected by row-level security policy for table \"{}\"{hint}",
                spg_storage::shown_relname(table)
            ),
        })
    }
}
