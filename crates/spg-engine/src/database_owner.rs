//! Who may create and drop a database, and who owns one.

mod drop;
mod home;

pub(crate) use home::fills_database;

use alloc::format;
use alloc::string::String;

use spg_storage::NonTableKind;

use crate::users::RoleFlags;
use crate::{Engine, EngineError};

impl Engine {
    /// A role's own attributes; never its members'.
    pub(crate) fn role_flags(&self, role: &str) -> RoleFlags {
        crate::role_directory::RoleDirectory::of(self)
            .entries()
            .iter()
            .find(|e| e.name == role)
            .map_or(RoleFlags::NONE, |e| e.flags)
    }

    /// `CREATE DATABASE`: a superuser, or a role with CREATEDB.
    pub(crate) fn check_create_database(&self) -> Result<(), EngineError> {
        if self.is_superuser() || self.role_flags(self.current_role()).createdb {
            return Ok(());
        }
        Err(EngineError::Unsupported(String::from(
            "permission denied to create database",
        )))
    }

    /// `CREATE DATABASE … OWNER role`: a role that exists, and one the
    /// role running it can become.
    pub(crate) fn check_create_database_owner(
        &self,
        owner: Option<&str>,
    ) -> Result<(), EngineError> {
        let Some(role) = owner else {
            return Ok(());
        };
        if !self.role_exists(role) {
            return Err(EngineError::Unsupported(format!(
                "role \"{role}\" does not exist"
            )));
        }
        self.require_can_set_role(role)
    }

    /// The role `OWNER` names owns a new database, else the role that made it.
    pub(crate) fn record_database_owner(&mut self, name: &str, owner: Option<&str>) {
        let owner = String::from(owner.unwrap_or(self.current_role()));
        self.active_catalog_mut()
            .set_object_owner(NonTableKind::Database, name, &owner);
    }

    /// The owner `pg_database.datdba` names; the bootstrap superuser for a
    /// database no `CREATE DATABASE` made.
    pub(crate) fn database_owner(&self, name: &str) -> Option<&str> {
        self.active_catalog()
            .object_owner(NonTableKind::Database, name)
    }

    /// `DROP DATABASE`: its owner, or a role with the owner's privileges.
    pub(crate) fn check_drop_database(&self, name: &str) -> Result<(), EngineError> {
        self.require_owner(self.database_owner(name), || format!("database {name}"))
    }

    /// `ALTER DATABASE name OWNER TO role`: its owner, able to become
    /// `role`, and with CREATEDB unless a superuser.
    pub(crate) fn alter_database_owner(
        &mut self,
        name: &str,
        role: &str,
    ) -> Result<(), EngineError> {
        let current = self.session_param("spg.database").unwrap_or("spg") == name;
        if !current && !self.active_catalog().created_databases().contains(name) {
            return Err(EngineError::Raised {
                sqlstate: alloc::borrow::Cow::Borrowed("3D000"),
                message: format!("database \"{name}\" does not exist"),
            });
        }
        self.check_drop_database(name)?;
        if !self.role_exists(role) {
            return Err(EngineError::Unsupported(format!(
                "role \"{role}\" does not exist"
            )));
        }
        if !self.is_superuser() {
            let me = self.current_role();
            let settable = role == me
                || self
                    .effective_users()
                    .settable_roles(me)
                    .contains(&role.to_ascii_lowercase());
            if !settable {
                return Err(EngineError::Unsupported(format!(
                    "must be able to SET ROLE \"{role}\""
                )));
            }
            if !self.role_flags(me).createdb {
                return Err(EngineError::Unsupported(String::from(
                    "permission denied to change owner of database",
                )));
            }
        }
        if current {
            let old = self.database_acl_owner();
            if let Some(acl) = self.active_catalog_mut().database_acl_mut() {
                crate::acl::list::change_owner(acl, &old, role);
            }
        }
        self.made_database_acl_follows(name, Some(role));
        self.active_catalog_mut()
            .set_object_owner(NonTableKind::Database, name, role);
        Ok(())
    }
}
