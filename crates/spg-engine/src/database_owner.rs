//! Who may create and drop a database, and who owns one.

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

    /// The role that ran `CREATE DATABASE name` owns it.
    pub(crate) fn record_database_owner(&mut self, name: &str) {
        let me = String::from(self.current_role());
        self.active_catalog_mut()
            .set_object_owner(NonTableKind::Database, name, &me);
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
}
