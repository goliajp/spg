//! Each database's own ACL. A database `CREATE DATABASE` made keeps its
//! list by its number, which stays with it through a rename; the name the
//! session connected under and the three a cluster is made with share the
//! data directory's list, as they share its data.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{AclItem, OidClass};

use crate::acl::list::{self, Change, DATABASE, Target};
use crate::role_directory::RoleDirectory;
use crate::{Engine, EngineError};

/// The object-ACL kind a made database's list is kept under.
const KIND: u8 = b'd';

impl Engine {
    /// The number of `name` when `CREATE DATABASE` made it.
    fn made_database_oid(&self, name: &str) -> Option<u32> {
        let cat = self.active_catalog();
        cat.created_databases()
            .contains(name)
            .then(|| cat.oid_of(OidClass::Database, name))
            .flatten()
    }

    /// The list in force on the database `name`, `None` for the default.
    pub(crate) fn database_acl_of(&self, name: &str) -> Option<Vec<AclItem>> {
        let cat = self.active_catalog();
        let acl = match self.made_database_oid(name) {
            Some(oid) => cat.object_acl_of(KIND, oid),
            None => cat.database_acl(),
        };
        acl.map(<[AclItem]>::to_vec)
    }

    /// The owner of the database `name`'s list.
    pub(crate) fn database_owner_name(&self, name: &str) -> String {
        self.database_owner(name).map_or_else(
            || String::from(RoleDirectory::of(self).owner_name(None)),
            String::from,
        )
    }

    /// What `roles` hold on the database `name`.
    pub(crate) fn database_privs_on(&self, name: &str, roles: &BTreeSet<String>) -> u16 {
        let acl = self.database_acl_of(name);
        list::held(
            acl.as_deref(),
            DATABASE,
            &self.database_owner_name(name),
            roles,
        )
    }

    /// GRANT or REVOKE on a made database's own list; `false` for one
    /// that shares the data directory's.
    pub(crate) fn acl_apply_made_database(
        &mut self,
        name: &str,
        change: &Change<'_>,
    ) -> Result<bool, EngineError> {
        let Some(oid) = self.made_database_oid(name) else {
            return Ok(false);
        };
        let owner = self.database_owner_name(name);
        let in_force = self
            .database_acl_of(name)
            .unwrap_or_else(|| DATABASE.list(&owner));
        let target = Target {
            kind: "database",
            name,
            owner: &owner,
        };
        let Some((mask, grantor)) =
            self.grant_authority(&target, &in_force, change.mask, change.grant)?
        else {
            return Ok(true);
        };
        let mut next = in_force;
        list::edit(
            &mut next,
            mask,
            change.grantees,
            change.grant,
            change.grant_option,
            &grantor,
        );
        self.active_catalog_mut()
            .set_object_acl(KIND, oid, Some(next));
        Ok(true)
    }

    /// A made database's list, when it is dropped or changes owner.
    pub(crate) fn made_database_acl_follows(&mut self, name: &str, new_owner: Option<&str>) {
        let Some(oid) = self.made_database_oid(name) else {
            return;
        };
        let next = match (new_owner, self.database_acl_of(name)) {
            (Some(new), Some(mut acl)) => {
                list::change_owner(&mut acl, &self.database_owner_name(name), new);
                Some(acl)
            }
            _ => None,
        };
        if new_owner.is_none() || next.is_some() {
            self.active_catalog_mut().set_object_acl(KIND, oid, next);
        }
    }

    /// The made databases whose list names `role`.
    pub(crate) fn databases_granting(&self, role: &str) -> Vec<String> {
        let names: Vec<String> = self
            .active_catalog()
            .created_databases()
            .iter()
            .cloned()
            .collect();
        names
            .into_iter()
            .filter(|n| {
                let acl = self.database_acl_of(n);
                acl.iter()
                    .flatten()
                    .any(|a| a.grantee.eq_ignore_ascii_case(role))
            })
            .collect()
    }
}
