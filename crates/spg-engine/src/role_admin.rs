//! Who may manage roles.
//!
//! SPG records neither the CREATEROLE attribute nor the ADMIN option:
//! `pg_roles.rolcreaterole` is `rolsuper`, and a membership is never
//! granted WITH ADMIN OPTION. So outside a superuser session every check
//! here answers as PostgreSQL 18 answers a role that holds neither, with
//! its sentences and DETAIL lines.

use crate::{Engine, EngineError};
use alloc::format;
use alloc::string::String;

fn denied(what: &str, detail: &str) -> EngineError {
    EngineError::Unsupported(format!("permission denied to {what} DETAIL: {detail}"))
}

impl Engine {
    /// The login's own superuser attribute. An unverified login only names
    /// itself, so it carries no privilege of that name and the session
    /// stays the superuser it has always been.
    pub(crate) fn session_user_is_superuser(&self) -> bool {
        !self.session_is_authenticated() || self.role_is_superuser(self.session_user())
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
                .memberships_of_transitive(me)
                .contains(&role.to_ascii_lowercase())
        {
            return Ok(());
        }
        Err(EngineError::Unsupported(format!(
            "permission denied to set role \"{role}\""
        )))
    }

    pub(crate) fn check_create_role(&self) -> Result<(), EngineError> {
        if self.is_superuser() {
            return Ok(());
        }
        Err(denied(
            "create role",
            "Only roles with the CREATEROLE attribute may create roles.",
        ))
    }

    pub(crate) fn check_drop_role(&self) -> Result<(), EngineError> {
        if self.is_superuser() {
            return Ok(());
        }
        Err(denied(
            "drop role",
            "Only roles with the CREATEROLE attribute and the ADMIN option on the target roles may drop roles.",
        ))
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
        if role == self.current_role() {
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
            (Some(r), _) if r == self.current_role() => Ok(()),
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
    pub(crate) fn check_role_membership(
        &self,
        roles: &[String],
        grant: bool,
    ) -> Result<(), EngineError> {
        if self.is_superuser() {
            return Ok(());
        }
        let verb = if grant { "grant" } else { "revoke" };
        let Some(r) = roles.first() else {
            return Ok(());
        };
        let detail = if self.role_is_superuser(r) {
            format!(
                "Only roles with the SUPERUSER attribute may {verb} roles with the SUPERUSER attribute."
            )
        } else {
            format!("Only roles with the ADMIN option on role \"{r}\" may {verb} this role.")
        };
        Err(denied(&format!("{verb} role \"{r}\""), &detail))
    }
}
