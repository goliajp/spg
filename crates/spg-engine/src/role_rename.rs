//! `ALTER ROLE … RENAME TO`. The role keeps its oid; every owner, grant,
//! policy, membership and per-role setting that named
//! it names the new name (`Catalog::rename_role_references`).

use alloc::format;
use alloc::string::String;

use crate::{Engine, EngineError};

fn refused(msg: alloc::string::String) -> EngineError {
    EngineError::Unsupported(msg)
}

impl Engine {
    pub(crate) fn rename_role(&mut self, old: &str, new: &str) -> Result<(), EngineError> {
        self.check_drop_role()?;
        if !self.role_exists(old) {
            return Err(refused(format!("role \"{old}\" does not exist")));
        }
        if old == self.session_user() {
            return Err(refused("session user cannot be renamed".into()));
        }
        if old == self.current_role() {
            return Err(refused("current user cannot be renamed".into()));
        }
        if new.starts_with("pg_") {
            return Err(refused(format!(
                "role name \"{new}\" is reserved DETAIL: Role names starting with \"pg_\" are reserved."
            )));
        }
        if self.role_exists(new) {
            return Err(refused(format!("role \"{new}\" already exists")));
        }
        self.role_ddl_users_mut()
            .rename(old, new)
            .map_err(|_| refused(format!("cannot rename role \"{old}\"")))?;
        self.active_catalog_mut().rename_role_references(old, new);
        Ok(())
    }
}

impl Engine {
    /// `ALTER ROLE … <attribute>…`.
    fn alter_role_attributes(
        &mut self,
        name: &str,
        a: &spg_sql::ast::RoleAttrs,
    ) -> Result<(), EngineError> {
        let superuser = a.superuser;
        if name.starts_with("pg_") {
            return Err(refused(format!(
                "role name \"{name}\" is reserved DETAIL: Cannot alter reserved roles."
            )));
        }
        if !self.role_exists(name) {
            return Err(refused(format!("role \"{name}\" does not exist")));
        }
        if !self.is_superuser() {
            let detail = if superuser.is_some() {
                String::from(
                    "Only roles with the SUPERUSER attribute may change the SUPERUSER attribute.",
                )
            } else {
                format!(
                    "Only roles with the CREATEROLE attribute and the ADMIN option on role \"{name}\" may alter this role."
                )
            };
            return Err(refused(format!(
                "permission denied to alter role DETAIL: {detail}"
            )));
        }
        let dir = crate::role_directory::RoleDirectory::of(self);
        let Some(now) = dir.entries().iter().find(|e| e.name == name) else {
            return Err(refused(format!("role \"{name}\" does not exist")));
        };
        // the bootstrap superuser, and a login no CREATE ROLE made (SPG holds
        // it a superuser as it holds the bootstrap one)
        let undeclared = self.effective_users().get(name).is_none();
        let bootstrap = now.oid == crate::role_directory::BOOTSTRAP_OID || undeclared;
        if bootstrap && now.superuser && superuser == Some(false) {
            return Err(refused(String::from(
                "permission denied to alter role DETAIL: The bootstrap superuser must have the SUPERUSER attribute.",
            )));
        }
        let was = (now.can_login, now.inherit, now.superuser, now.flags);
        let want = (
            a.login.unwrap_or(was.0),
            a.inherit.unwrap_or(was.1),
            superuser.unwrap_or(was.2),
            self.role_flags_with(was.3, a)?,
        );
        if undeclared {
            // a role no CREATE ROLE made stays as it is
            return if want == was {
                Ok(())
            } else {
                Err(refused(format!("cannot alter role \"{name}\"")))
            };
        }
        let users = self.role_ddl_users_mut();
        users.set_attributes(name, want.0, want.1, want.2);
        users.set_flags(name, want.3);
        Ok(())
    }

    pub(crate) fn exec_alter_role_attributes(
        &mut self,
        s: &spg_sql::ast::Statement,
    ) -> Result<crate::QueryResult, EngineError> {
        let spg_sql::ast::Statement::AlterRoleAttributes {
            name,
            attrs,
            password,
        } = s
        else {
            unreachable!("called for ALTER ROLE attributes");
        };
        self.alter_role_attributes(name, attrs)?;
        if let Some(pw) = password {
            self.check_alter_role_password(name)?;
            self.alter_user_password(name, pw.as_deref())
                .map_err(|e| refused(format!("ALTER ROLE: {e}")))?;
        }
        Ok(crate::QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }
}
