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

pub(crate) mod path;
mod schema_usage;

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
        // a temporary object goes in the session's own namespace, which TEMPORARY on the
        // database lets it make
        let temporary = match stmt {
            Statement::CreateTable(s) => s.temporary,
            Statement::CreateSequence(s) => s.temporary,
            Statement::CreateView(s) => s.temporary,
            Statement::CreateMaterializedView(s) => s.temporary,
            _ => false,
        };
        if temporary {
            // PostgreSQL points a CREATE TABLE's refusal at the table's name
            return self.acl_require_database_temp().map_err(|e| match stmt {
                Statement::CreateTable(s) => EngineError::At {
                    token: s.name_token,
                    inner: alloc::boxed::Box::new(e),
                },
                _ => e,
            });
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
        // a written catalog schema is kept in the name, not in its key
        let schema = match written.split_once(spg_sql::namespace::SEP) {
            Some((s @ ("pg_catalog" | "information_schema"), _)) => s,
            _ => spg_sql::namespace::schema_of(&key),
        };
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

    /// The session's names with the schemas its role may not use left off
    /// the search path, as PostgreSQL's path skips them; recomputed each
    /// statement, since a grant or a SET ROLE changes the answer.
    pub(crate) fn usable_names(&self) -> alloc::sync::Arc<spg_storage::name_context::NameContext> {
        let mut names = self.sess().names.clone();
        // `$user` is the current role, which a SET ROLE since changed
        if self.sess().path_role != self.current_role() {
            let n = alloc::sync::Arc::make_mut(&mut names);
            (n.search_path, n.temp_slot) = self.search_path_for(self.current_role());
        }
        if matches!(self.world, crate::world::WorldRef::Detached) || !self.acts_on_grants_alone() {
            return names;
        }
        let usable = |s: &String| self.schema_usable(s);
        if names.search_path.iter().all(usable) {
            return names;
        }
        let n = alloc::sync::Arc::make_mut(&mut names);
        // `pg_temp` keeps its place among the schemas left
        n.temp_slot =
            (n.temp_slot).map(|k| n.search_path[..k].iter().filter(|s| usable(s)).count());
        n.search_path.retain(usable);
        names
    }

    /// The `search_path` setting as the schemas an unqualified name is looked
    /// for in: PostgreSQL's spelling, entries maybe quoted, `$user` read as
    /// `role`, `pg_temp` and `pg_catalog` left to their own rules; and
    /// where `pg_temp` is written on it.
    pub(crate) fn search_path_for(&self, role: &str) -> (alloc::vec::Vec<String>, Option<usize>) {
        let raw = self
            .session_param("search_path")
            .unwrap_or("\"$user\", public");
        path_at(raw, role)
    }

    /// USAGE on the schema a relation key is in; a bare name nothing
    /// answers to (`\0t`) is the lookup's to report.
    pub(crate) fn acl_require_usage(&self, key: &str) -> Result<(), EngineError> {
        let schema = spg_sql::namespace::schema_of(key);
        if !self.acts_on_grants_alone() || schema.is_empty() {
            return Ok(());
        }
        self.acl_require_schema(schema, priv_bits::USAGE)
    }

    /// Whether the session's role may look names up through `schema`.
    pub(crate) fn schema_usable(&self, schema: &str) -> bool {
        !self.acts_on_grants_alone() || self.acl_require_schema(schema, priv_bits::USAGE).is_ok()
    }

    /// [`Self::acl_require_usage`]'s refusal as text, for an evaluation
    /// that reports its own errors.
    pub(crate) fn usage_denied(&self, key: &str) -> Option<String> {
        self.acl_require_usage(key).err().map(|_| {
            alloc::format!(
                "permission denied for schema {}",
                spg_sql::namespace::schema_of(key)
            )
        })
    }

    /// The refusal for a name WRITTEN as `schema.name` (a regprocedure's
    /// argument list after it), when the role lacks USAGE on that schema.
    /// A schema that is not there is the lookup's own error.
    pub(crate) fn written_usage_denied(&self, written: &str) -> Option<String> {
        let head = written.split('(').next()?;
        let (schema, _) = head.trim().rsplit_once('.')?;
        let schema = schema.trim().trim_matches('"');
        if !self.acts_on_grants_alone() || !self.active_catalog().schema_exists(schema) {
            return None;
        }
        self.acl_require_schema(schema, priv_bits::USAGE)
            .err()
            .map(|_| alloc::format!("permission denied for schema {schema}"))
    }

    fn acl_require_schema(&self, schema: &str, wanted: u16) -> Result<(), EngineError> {
        let roles = self.effective_users().effective_roles(self.current_role());
        let held = crate::schema_acl::schema_privs_of(self.active_catalog(), schema, &roles)
            | crate::predefined_roles::schema_privs(&roles);
        if held & wanted != 0 {
            return Ok(());
        }
        Err(EngineError::Unsupported(alloc::format!(
            "permission denied for schema {schema}"
        )))
    }

    /// The database the session is connected to, as an error names it.
    fn connected_database(&self) -> String {
        let db = self.sess().session_params.get("spg.database").cloned();
        db.unwrap_or_else(|| String::from("spg"))
    }

    fn acl_require_database_temp(&self) -> Result<(), EngineError> {
        let roles = self.effective_users().effective_roles(self.current_role());
        if !self.acts_on_grants_alone() || self.database_privs(&roles) & priv_bits::TEMPORARY != 0 {
            return Ok(());
        }
        // once the session's namespace is made, it is that schema PostgreSQL names
        if let Some(prefix) = &self.sess().names.temp_prefix {
            let n = crate::Engine::temp_session_of(prefix).unwrap_or(0);
            return Err(EngineError::Unsupported(alloc::format!(
                "permission denied for schema pg_temp_{n}"
            )));
        }
        Err(EngineError::Unsupported(alloc::format!(
            "permission denied to create temporary tables in database \"{}\"",
            self.connected_database()
        )))
    }

    /// CREATE on the connected database, as making, renaming or giving
    /// away a schema needs it.
    pub(crate) fn acl_require_database_create(&self) -> Result<(), EngineError> {
        if !self.acts_on_grants_alone() {
            return Ok(());
        }
        let roles = self.effective_users().effective_roles(self.current_role());
        if self.database_privs(&roles) & priv_bits::CREATE != 0 {
            return Ok(());
        }
        Err(EngineError::Unsupported(alloc::format!(
            "permission denied for database {}",
            self.connected_database()
        )))
    }
}

/// The schemas a `search_path` value `raw` searches, `$user` as `role`.
pub(crate) fn path_of(raw: &str, role: &str) -> alloc::vec::Vec<String> {
    path_at(raw, role).0
}

/// [`path_of`], and where `pg_temp` is written on it (see
/// `NameContext::temp_slot`).
pub(crate) fn path_at(raw: &str, role: &str) -> (alloc::vec::Vec<String>, Option<usize>) {
    let mut path: alloc::vec::Vec<String> = alloc::vec::Vec::new();
    let (mut slot, mut catalog_first) = (None, false);
    for e in path::entries(raw) {
        let (temp, catalog) = (
            e.eq_ignore_ascii_case("pg_temp"),
            e.eq_ignore_ascii_case("pg_catalog"),
        );
        if slot.is_none() && !catalog_first {
            slot = temp.then_some(path.len());
            catalog_first = catalog;
        }
        if e.is_empty() || temp || catalog {
            continue;
        }
        let name = if e == "$user" { String::from(role) } else { e };
        if !path.contains(&name) {
            path.push(name);
        }
    }
    (path, slot)
}
