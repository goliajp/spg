//! A schema's USAGE and CREATE, and the database's CREATE, as a statement
//! meets them.
//!
//! PostgreSQL 18.6: a name in schema s needs USAGE on s (`permission denied
//! for schema s`); making an object in s needs CREATE on s; making a schema
//! needs CREATE on the database. A superuser passes. An account with one of
//! SPG's `ROLE '…'` tiers keeps what it had before these checks existed:
//! only `public`'s CREATE was asked of it.

use alloc::string::String;

use spg_sql::ast::Statement;
use spg_storage::priv_bits;

use crate::{Engine, EngineError};

impl Engine {
    /// The session acts on its grants alone: not a superuser, and no
    /// account-wide tier.
    fn acts_on_grants_alone(&self) -> bool {
        !self.is_superuser() && self.coarse_tier_privs() == 0
    }

    /// CREATE on the schema a statement makes its object in, or on the
    /// database for `CREATE SCHEMA`.
    pub(crate) fn acl_require_create(&self, stmt: &Statement) -> Result<(), EngineError> {
        if self.is_superuser() {
            return Ok(());
        }
        let written = match stmt {
            Statement::CreateTable(s) => &s.name,
            Statement::CreateSequence(s) => &s.name,
            Statement::CreateView(s) => &s.name,
            Statement::CreateMaterializedView(s) => &s.name,
            Statement::CreateType(s) => &s.name,
            Statement::CreateDomain(s) => &s.name,
            Statement::CreateFunction(s) => &s.name,
            Statement::CreateSchema(_) => return self.acl_require_database_create(),
            _ => return Ok(()),
        };
        // A schema that does not exist is the statement's own error.
        let Ok(key) = self.active_catalog().function_create_key(written) else {
            return Ok(());
        };
        let schema = spg_sql::namespace::schema_of(&key);
        if schema != "public" && !self.acts_on_grants_alone() {
            return Ok(());
        }
        self.acl_require_schema(schema, priv_bits::CREATE)
    }

    /// CREATE on `schema` for `role` (the current one when `None`), as
    /// renaming an object there, moving one there or giving one to `role`
    /// needs it.
    pub(crate) fn require_schema_create_for(
        &self,
        schema: &str,
        role: Option<&str>,
    ) -> Result<(), EngineError> {
        if self.is_superuser() || (schema != "public" && !self.acts_on_grants_alone()) {
            return Ok(());
        }
        let roles = self
            .effective_users()
            .effective_roles(role.unwrap_or(self.current_role()));
        if crate::schema_acl::schema_privs_of(self.active_catalog(), schema, &roles)
            & priv_bits::CREATE
            != 0
        {
            return Ok(());
        }
        Err(EngineError::Unsupported(alloc::format!(
            "permission denied for schema {schema}"
        )))
    }

    /// USAGE on the schema a relation key is in.
    pub(crate) fn acl_require_usage(&self, key: &str) -> Result<(), EngineError> {
        if !self.acts_on_grants_alone() {
            return Ok(());
        }
        self.acl_require_schema(spg_sql::namespace::schema_of(key), priv_bits::USAGE)
    }

    fn acl_require_schema(&self, schema: &str, wanted: u16) -> Result<(), EngineError> {
        let roles = self.effective_users().effective_roles(self.current_role());
        if crate::schema_acl::schema_privs_of(self.active_catalog(), schema, &roles) & wanted != 0 {
            return Ok(());
        }
        Err(EngineError::Unsupported(alloc::format!(
            "permission denied for schema {schema}"
        )))
    }

    fn acl_require_database_create(&self) -> Result<(), EngineError> {
        if !self.acts_on_grants_alone() {
            return Ok(());
        }
        let roles = self.effective_users().effective_roles(self.current_role());
        if crate::acl::database_privs_of(self.active_catalog(), &roles) & priv_bits::CREATE != 0 {
            return Ok(());
        }
        let database: String = self
            .sess()
            .session_params
            .get("spg.database")
            .cloned()
            .unwrap_or_else(|| String::from("spg"));
        Err(EngineError::Unsupported(alloc::format!(
            "permission denied for database {database}"
        )))
    }
}
