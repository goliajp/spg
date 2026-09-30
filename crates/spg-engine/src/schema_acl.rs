//! A schema's owner and ACL.
//!
//! PostgreSQL 18.6, measured: a schema belongs to the role `CREATE SCHEMA`
//! names in `AUTHORIZATION`, else to its creator, and starts with a NULL
//! `nspacl` meaning the owner holds USAGE and CREATE. The first GRANT or
//! REVOKE writes that default out and edits it; from then on the list is all
//! there is, so an owner who revokes from itself holds nothing, and an empty
//! list prints `{}`, not NULL. The three
//! built-in schemas start the same way with PUBLIC holding USAGE too, and
//! print that default rather than NULL. `ALTER SCHEMA … OWNER TO` renames
//! the old owner wherever it appears in the list, as grantee and as grantor.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::CreateSchemaStatement;
use spg_storage::{AclItem, Catalog, NonTableKind, priv_bits};

use crate::role_directory::RoleDirectory;

pub(crate) mod pg_namespace;
use crate::{Engine, EngineError, QueryResult};

/// PG's owner of the `public` schema — a bootstrap role, not a user.
pub(crate) const PUBLIC_SCHEMA_OWNER: &str = "pg_database_owner";

/// The role that owns `schema`. `None` is the bootstrap superuser: the
/// owner of the other built-in schemas, and of any schema made before
/// owners were recorded.
pub(crate) fn schema_owner<'a>(cat: &'a Catalog, schema: &str) -> Option<&'a str> {
    cat.schema_owner(schema)
        .or_else(|| (schema == "public").then_some(PUBLIC_SCHEMA_OWNER))
}

/// The ACL in force: the stored list, or the default a schema starts with.
fn effective_acl(cat: &Catalog, schema: &str, bootstrap: &str) -> Vec<AclItem> {
    if let Some(stored) = cat.schema_acl_of(schema) {
        return stored.to_vec();
    }
    let owner = String::from(schema_owner(cat, schema).unwrap_or(bootstrap));
    let mut acl = alloc::vec![AclItem {
        grantee: owner.clone(),
        privs: priv_bits::ALL_SCHEMA,
        grantable: 0,
        grantor: owner.clone(),
    }];
    if spg_storage::is_builtin_schema(schema) {
        acl.push(AclItem {
            grantee: String::new(),
            privs: priv_bits::USAGE,
            grantable: 0,
            grantor: owner,
        });
    }
    acl
}

/// The privileges `roles` (a role's effective set) hold on `schema`.
pub(crate) fn schema_privs_of(cat: &Catalog, schema: &str, roles: &BTreeSet<String>) -> u16 {
    effective_acl(cat, schema, crate::session::BOOTSTRAP_ROLE)
        .iter()
        .filter(|a| a.grantee.is_empty() || roles.iter().any(|r| a.grantee.eq_ignore_ascii_case(r)))
        .fold(0, |held, a| held | a.privs)
}

/// `pg_namespace.nspowner`.
pub(crate) fn schema_owner_oid(cat: &Catalog, dir: &RoleDirectory, schema: &str) -> i64 {
    dir.owner_oid(schema_owner(cat, schema))
}

/// `pg_namespace.nspacl`: NULL for a schema of our own nobody has granted
/// on, the default spelled out for a built-in one.
pub(crate) fn render_nspacl(cat: &Catalog, dir: &RoleDirectory, schema: &str) -> Option<String> {
    if cat.schema_acl_of(schema).is_none() && !spg_storage::is_builtin_schema(schema) {
        return None;
    }
    let acl = effective_acl(cat, schema, dir.owner_name(None));
    Some(crate::acl::render_acl_list(&acl).unwrap_or_else(|| String::from("{}")))
}

impl Engine {
    /// `CREATE SCHEMA [IF NOT EXISTS] [name] [AUTHORIZATION role]`.
    pub(crate) fn exec_create_schema(
        &mut self,
        s: CreateSchemaStatement,
    ) -> Result<QueryResult, EngineError> {
        let CreateSchemaStatement {
            name,
            authorization,
            if_not_exists,
        } = s;
        let owner = match &authorization {
            Some(r) => {
                let role = self.role_named_by(r);
                if !self.role_exists(&role) {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "role \"{role}\" does not exist"
                    )));
                }
                self.require_can_set_role(&role)?;
                role
            }
            None => String::from(self.current_role()),
        };
        let name = name.unwrap_or_else(|| owner.clone());
        if self.active_catalog().schema_exists(&name) {
            if if_not_exists {
                self.notice(alloc::format!("schema \"{name}\" already exists, skipping"));
            }
        } else {
            self.active_catalog_mut()
                .set_object_owner(NonTableKind::Schema, &name, &owner);
        }
        self.active_catalog_mut()
            .create_schema(name, if_not_exists)
            .map_err(EngineError::Storage)?;
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    pub(crate) fn alter_schema_owner(
        &mut self,
        schema: &str,
        role: &str,
    ) -> Result<(), EngineError> {
        if !self.role_exists(role) {
            return Err(EngineError::Unsupported(alloc::format!(
                "role \"{role}\" does not exist"
            )));
        }
        let cat = self.active_catalog();
        if !cat.schema_exists(schema) {
            return Err(schema_missing(schema));
        }
        self.require_schema_owner(schema)?;
        self.require_can_set_role(role)?;
        let bootstrap = String::from(RoleDirectory::of(self).owner_name(None));
        let cat = self.active_catalog();
        let old = String::from(schema_owner(cat, schema).unwrap_or(&bootstrap));
        let cat = self.active_catalog_mut();
        cat.set_object_owner(NonTableKind::Schema, schema, role);
        // With no list of its own the default follows the owner by itself.
        if let Some(acl) = cat.schema_acl_mut(schema) {
            crate::acl::list::change_owner(acl, &old, role);
        }
        Ok(())
    }

    /// GRANT / REVOKE on one schema; see `acl_list` for the rules.
    pub(crate) fn acl_apply_schema(
        &mut self,
        schema: &str,
        change: &crate::acl::list::Change<'_>,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        if !cat.schema_exists(schema) {
            return Err(schema_missing(schema));
        }
        let bootstrap = String::from(RoleDirectory::of(self).owner_name(None));
        let cat = self.active_catalog();
        let in_force = effective_acl(cat, schema, &bootstrap);
        let owner = String::from(schema_owner(cat, schema).unwrap_or(&bootstrap));
        let target = crate::acl::list::Target {
            kind: "schema",
            name: schema,
            owner: &owner,
        };
        let Some((mask, grantor)) =
            self.grant_authority(&target, &in_force, change.mask, change.grant)?
        else {
            return Ok(());
        };
        let mut next = in_force;
        crate::acl::list::edit(
            &mut next,
            mask,
            change.grantees,
            change.grant,
            change.grant_option,
            &grantor,
        );
        self.active_catalog_mut().set_schema_acl(schema, Some(next));
        Ok(())
    }
}

impl Engine {
    /// A superuser, or a role that has the owner's privileges.
    fn owns_schema(&self, schema: &str) -> bool {
        let bootstrap = String::from(RoleDirectory::of(self).owner_name(None));
        let owner = schema_owner(self.active_catalog(), schema).unwrap_or(&bootstrap);
        self.acts_as_owner(owner)
    }

    pub(crate) fn require_schema_owner(&self, schema: &str) -> Result<(), EngineError> {
        if self.owns_schema(schema) {
            return Ok(());
        }
        Err(EngineError::Unsupported(alloc::format!(
            "must be owner of schema {schema}"
        )))
    }

    /// Giving an object to `role` takes being able to become it.
    pub(crate) fn require_can_set_role(&self, role: &str) -> Result<(), EngineError> {
        let me = self.current_role();
        if self.is_superuser()
            || role.eq_ignore_ascii_case(me)
            || self
                .effective_users()
                .memberships_of_transitive(me)
                .iter()
                .any(|r| r.eq_ignore_ascii_case(role))
        {
            return Ok(());
        }
        Err(EngineError::Unsupported(alloc::format!(
            "must be able to SET ROLE \"{role}\""
        )))
    }
}

pub(crate) fn schema_missing(schema: &str) -> EngineError {
    EngineError::Unsupported(alloc::format!("schema \"{schema}\" does not exist"))
}

impl Engine {
    /// `ALTER SCHEMA s RENAME TO t`, which reported success and renamed
    /// nothing. The owner and the ACL go with the name. A schema holding
    /// relations is refused out loud: their keys carry the schema name,
    /// and moving them is not done yet.
    pub(crate) fn rename_schema(&mut self, schema: &str, to: &str) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        if !cat.schema_exists(schema) {
            return Err(schema_missing(schema));
        }
        if to.len() >= 3 && to[..3].eq_ignore_ascii_case("pg_") {
            return Err(EngineError::Unsupported(alloc::format!(
                "unacceptable schema name \"{to}\"\nDETAIL:  The prefix \"pg_\" is reserved for system schemas."
            )));
        }
        if cat.schema_exists(to) {
            return Err(EngineError::Unsupported(alloc::format!(
                "schema \"{to}\" already exists"
            )));
        }
        self.require_schema_owner(schema)?;
        if spg_storage::is_builtin_schema(schema)
            || !self.relations_in_schema(schema).is_empty()
            || !self.functions_in_schema(schema).is_empty()
            || !self.types_in_schema(schema).is_empty()
        {
            return Err(EngineError::Unsupported(alloc::format!(
                "ALTER SCHEMA {schema} RENAME TO: renaming a schema that holds relations or functions is not supported"
            )));
        }
        let owner = cat.schema_owner(schema).map(String::from);
        let acl = cat.schema_acl_of(schema).map(<[AclItem]>::to_vec);
        let cat = self.active_catalog_mut();
        cat.drop_schema(schema).map_err(EngineError::Storage)?;
        cat.create_schema(String::from(to), false)
            .map_err(EngineError::Storage)?;
        if let Some(o) = owner {
            cat.set_object_owner(NonTableKind::Schema, to, &o);
        }
        cat.set_schema_acl(to, acl);
        Ok(())
    }
}
