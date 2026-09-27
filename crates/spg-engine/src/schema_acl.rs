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
                self.notice(alloc::format!("schema {name:?} already exists, skipping"));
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
        let Some(acl) = cat.schema_acl_mut(schema) else {
            return Ok(());
        };
        for a in acl.iter_mut() {
            if a.grantee.eq_ignore_ascii_case(&old) {
                a.grantee = String::from(role);
            }
            if a.grantor.eq_ignore_ascii_case(&old) {
                a.grantor = String::from(role);
            }
        }
        // The new owner may already have had an entry of its own.
        let mut merged: Vec<AclItem> = Vec::with_capacity(acl.len());
        for a in acl.drain(..) {
            match merged
                .iter_mut()
                .find(|m| m.grantee == a.grantee && m.grantor == a.grantor)
            {
                Some(m) => {
                    m.privs |= a.privs;
                    m.grantable |= a.grantable;
                }
                None => merged.push(a),
            }
        }
        *acl = merged;
        Ok(())
    }

    /// GRANT / REVOKE on one schema. The first one writes the default list
    /// out, so a `REVOKE` of something never granted still leaves
    /// `{owner=UC/owner}` behind, as PostgreSQL does.
    pub(crate) fn acl_apply_schema(
        &mut self,
        schema: &str,
        mask: u16,
        grantees: &[String],
        grant: bool,
        grant_option: bool,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        if !cat.schema_exists(schema) {
            return Err(schema_missing(schema));
        }
        let bootstrap = String::from(RoleDirectory::of(self).owner_name(None));
        let cat = self.active_catalog();
        let defaults = effective_acl(cat, schema, &bootstrap);
        let owner = String::from(schema_owner(cat, schema).unwrap_or(&bootstrap));
        let Some((mask, grantor)) =
            self.schema_grant_authority(schema, &defaults, owner, mask, grant)?
        else {
            return Ok(());
        };
        let acl = self
            .active_catalog_mut()
            .schema_acl_or_insert_with(schema, || defaults);
        for g in grantees {
            let at = acl.iter().position(|a| a.grantee.eq_ignore_ascii_case(g));
            match (grant, at) {
                (true, Some(i)) => {
                    acl[i].privs |= mask;
                    if grant_option {
                        acl[i].grantable |= mask;
                    }
                }
                (true, None) => acl.push(AclItem {
                    grantee: g.clone(),
                    privs: mask,
                    grantable: if grant_option { mask } else { 0 },
                    grantor: grantor.clone(),
                }),
                (false, Some(i)) => {
                    acl[i].grantable &= !mask;
                    if !grant_option {
                        acl[i].privs &= !mask;
                    }
                    if acl[i].privs == 0 {
                        acl.remove(i);
                    }
                }
                (false, None) => {}
            }
        }
        Ok(())
    }
}

impl Engine {
    /// A superuser, or a role that has the owner's privileges.
    fn owns_schema(&self, schema: &str) -> bool {
        if self.is_superuser() {
            return true;
        }
        let bootstrap = String::from(RoleDirectory::of(self).owner_name(None));
        let owner = schema_owner(self.active_catalog(), schema).unwrap_or(&bootstrap);
        self.effective_users()
            .effective_roles(self.current_role())
            .iter()
            .any(|r| r.eq_ignore_ascii_case(owner))
    }

    fn require_schema_owner(&self, schema: &str) -> Result<(), EngineError> {
        if self.owns_schema(schema) {
            return Ok(());
        }
        Err(EngineError::Unsupported(alloc::format!(
            "must be owner of schema {schema}"
        )))
    }

    /// Giving an object to `role` takes being able to become it.
    fn require_can_set_role(&self, role: &str) -> Result<(), EngineError> {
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

    /// What a GRANT or REVOKE by the current role may touch, and the grantor
    /// it is recorded under. The owner grants as the owner; anyone else only
    /// what it holds WITH GRANT OPTION, as itself — and, holding nothing at
    /// all, is refused. `None`: nothing to do, a WARNING already said so.
    fn schema_grant_authority(
        &mut self,
        schema: &str,
        acl: &[AclItem],
        owner: String,
        mask: u16,
        grant: bool,
    ) -> Result<Option<(u16, String)>, EngineError> {
        if self.owns_schema(schema) {
            return Ok(Some((mask, owner)));
        }
        let roles = self.effective_users().effective_roles(self.current_role());
        let (mut held, mut grantable) = (0, 0);
        for a in acl {
            if roles.iter().any(|r| a.grantee.eq_ignore_ascii_case(r)) {
                held |= a.privs;
                grantable |= a.grantable;
            } else if a.grantee.is_empty() {
                held |= a.privs;
            }
        }
        if held == 0 {
            return Err(EngineError::Unsupported(alloc::format!(
                "permission denied for schema {schema}"
            )));
        }
        let (none, some) = if grant {
            (
                "no privileges were granted",
                "not all privileges were granted",
            )
        } else {
            (
                "no privileges could be revoked",
                "not all privileges could be revoked",
            )
        };
        if grantable & mask == 0 {
            self.warning(alloc::format!("{none} for \"{schema}\""));
            return Ok(None);
        }
        if grantable & mask != mask {
            self.warning(alloc::format!("{some} for \"{schema}\""));
        }
        Ok(Some((grantable & mask, String::from(self.current_role()))))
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
        if spg_storage::is_builtin_schema(schema) || !self.relations_in_schema(schema).is_empty() {
            return Err(EngineError::Unsupported(alloc::format!(
                "ALTER SCHEMA {schema} RENAME TO: renaming a schema that holds relations is not supported"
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
