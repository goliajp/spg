//! Who may manage roles: a superuser, or a role with CREATEROLE and the
//! ADMIN option on the role it touches, refused in PostgreSQL 18's
//! sentences and DETAIL lines.

use crate::{Engine, EngineError};
use alloc::format;

fn denied(what: &str, detail: &str) -> EngineError {
    EngineError::Unsupported(format!("permission denied to {what} DETAIL: {detail}"))
}

impl Engine {
    /// The login's own superuser attribute. An unverified login only names
    /// itself, so it carries no privilege of that name and the session
    /// stays the superuser it has always been.
    pub(crate) fn session_user_is_superuser(&self) -> bool {
        !(self.session_is_authenticated() || self.session_authorization_switched())
            || self.role_is_superuser(self.session_user())
    }

    /// `SET ROLE` and `SET SESSION AUTHORIZATION` are settings in
    /// PostgreSQL, and a setting's value that names no role is 22023.
    pub(crate) fn check_role_setting_names_a_role(&self, role: &str) -> Result<(), EngineError> {
        if self.role_exists(role) {
            return Ok(());
        }
        Err(EngineError::Raised {
            sqlstate: alloc::borrow::Cow::Borrowed("22023"),
            message: format!("role \"{role}\" does not exist"),
        })
    }

    /// `SET ROLE role`: the session user must be a member of it, unless it
    /// is a superuser.
    pub(crate) fn check_set_role(&self, role: &str) -> Result<(), EngineError> {
        let me = self.session_user();
        if self.session_user_is_superuser()
            || role == me
            || self
                .effective_users()
                .settable_roles(me)
                .contains(&role.to_ascii_lowercase())
        {
            return Ok(());
        }
        Err(EngineError::Unsupported(format!(
            "permission denied to set role \"{role}\""
        )))
    }

    /// `CREATE ROLE` asking for `superuser` and `flags`: a CREATEROLE role
    /// may hand out only the attributes it has, and never SUPERUSER.
    pub(crate) fn check_create_role(
        &self,
        superuser: bool,
        flags: &crate::users::RoleFlags,
    ) -> Result<(), EngineError> {
        if self.is_superuser() {
            return Ok(());
        }
        let mine = self.role_flags(self.current_role());
        if !mine.createrole {
            return Err(denied(
                "create role",
                "Only roles with the CREATEROLE attribute may create roles.",
            ));
        }
        let lacking = [
            ("SUPERUSER", superuser, false),
            ("CREATEDB", flags.createdb, mine.createdb),
            ("REPLICATION", flags.replication, mine.replication),
            ("BYPASSRLS", flags.bypassrls, mine.bypassrls),
        ]
        .into_iter()
        .find(|(_, wanted, held)| *wanted && !held);
        match lacking {
            Some((a, _, _)) => Err(denied(
                "create role",
                &format!(
                    "Only roles with the {a} attribute may create roles with the {a} attribute."
                ),
            )),
            None => Ok(()),
        }
    }

    /// `DROP ROLE`: CREATEROLE first, then ADMIN on each `role`.
    pub(crate) fn check_drop_role(&self, role: Option<&str>) -> Result<(), EngineError> {
        match role {
            Some(r) => self.check_role_admin("drop role", "drop", r),
            None if self.is_superuser() || self.role_flags(self.current_role()).createrole => {
                Ok(())
            }
            None => Err(denied(
                "drop role",
                "Only roles with the CREATEROLE attribute and the ADMIN option on the target roles may drop roles.",
            )),
        }
    }

    /// `what` (`drop role`) done to `role` as `verb` (`drop`): a superuser
    /// only to a superuser, and otherwise CREATEROLE and ADMIN on it.
    pub(crate) fn check_role_admin(
        &self,
        what: &str,
        verb: &str,
        role: &str,
    ) -> Result<(), EngineError> {
        if self.is_superuser() {
            return Ok(());
        }
        if self.role_is_superuser(role) {
            return Err(denied(
                what,
                &format!(
                    "Only roles with the SUPERUSER attribute may {verb} roles with the SUPERUSER attribute."
                ),
            ));
        }
        if self.administers(role) {
            return Ok(());
        }
        Err(denied(
            what,
            &format!(
                "Only roles with the CREATEROLE attribute and the ADMIN option on role \"{role}\" may {verb} this role."
            ),
        ))
    }

    /// May the current role administer `role`: CREATEROLE and ADMIN on it?
    pub(crate) fn administers(&self, role: &str) -> bool {
        self.role_flags(self.current_role()).createrole
            && self.effective_users().has_admin(self.current_role(), role)
    }

    /// `ALTER ROLE role <attribute>…`, for a role that exists.
    pub(crate) fn check_alter_role_attrs(
        &self,
        role: &str,
        a: &spg_sql::ast::RoleAttrs,
    ) -> Result<(), EngineError> {
        if self.is_superuser() {
            return Ok(());
        }
        let alter = |detail: &str| Err(denied("alter role", detail));
        if self.role_is_superuser(role) {
            return alter(
                "Only roles with the SUPERUSER attribute may alter roles with the SUPERUSER attribute.",
            );
        }
        if a.superuser.is_some() {
            return alter(
                "Only roles with the SUPERUSER attribute may change the SUPERUSER attribute.",
            );
        }
        if !self.administers(role) {
            return alter(&format!(
                "Only roles with the CREATEROLE attribute and the ADMIN option on role \"{role}\" may alter this role."
            ));
        }
        let mine = self.role_flags(self.current_role());
        for (word, said, held) in [
            ("CREATEDB", a.createdb, mine.createdb),
            ("REPLICATION", a.replication, mine.replication),
            ("BYPASSRLS", a.bypassrls, mine.bypassrls),
        ] {
            if said.is_some() && !held {
                return alter(&format!(
                    "Only roles with the {word} attribute may change the {word} attribute."
                ));
            }
        }
        Ok(())
    }

    /// `ALTER ROLE role PASSWORD …`, for a role that exists.
    pub(crate) fn check_alter_role_password(&self, role: &str) -> Result<(), EngineError> {
        if self.is_superuser() {
            return Ok(());
        }
        if self.role_is_superuser(role) {
            return Err(denied(
                "alter role",
                "Only roles with the SUPERUSER attribute may alter roles with the SUPERUSER attribute.",
            ));
        }
        if role == self.current_role() || self.administers(role) {
            return Ok(());
        }
        Err(denied(
            "alter role",
            "To change another role's password, the current user must have the CREATEROLE attribute and the ADMIN option on the role.",
        ))
    }

    /// `ALTER ROLE … SET` / `ALTER DATABASE … SET`, for a scope that exists.
    pub(crate) fn check_alter_role_setting(
        &self,
        role: Option<&str>,
        database: Option<&str>,
    ) -> Result<(), EngineError> {
        if self.is_superuser() {
            return Ok(());
        }
        match (role, database) {
            (Some(r), _) if self.role_is_superuser(r) => Err(denied(
                "alter role",
                "Only roles with the SUPERUSER attribute may alter roles with the SUPERUSER attribute.",
            )),
            (Some(r), _) if r == self.current_role() || self.administers(r) => Ok(()),
            (Some(r), _) => Err(denied(
                "alter role",
                &format!(
                    "Only roles with the CREATEROLE attribute and the ADMIN option on role \"{r}\" may alter this role."
                ),
            )),
            // `ALTER DATABASE d SET` and `ALTER ROLE ALL IN DATABASE d SET`
            // alike; the bootstrap superuser owns the database.
            (None, Some(d)) => Err(EngineError::Unsupported(format!(
                "must be owner of database {d}"
            ))),
            (None, None) => Err(denied(
                "alter setting",
                "Only roles with the SUPERUSER attribute may alter settings globally.",
            )),
        }
    }

    /// `GRANT role TO …` / `REVOKE role FROM …`, for roles that exist.
    pub(crate) fn check_role_membership(&self, r: &str, grant: bool) -> Result<(), EngineError> {
        if self.is_superuser() {
            return Ok(());
        }
        let verb = if grant { "grant" } else { "revoke" };
        let superuser = self.role_is_superuser(r);
        if !superuser && self.effective_users().has_admin(self.current_role(), r) {
            return Ok(());
        }
        let detail = if superuser {
            format!(
                "Only roles with the SUPERUSER attribute may {verb} roles with the SUPERUSER attribute."
            )
        } else {
            format!("Only roles with the ADMIN option on role \"{r}\" may {verb} this role.")
        };
        Err(denied(&format!("{verb} role \"{r}\""), &detail))
    }
}
