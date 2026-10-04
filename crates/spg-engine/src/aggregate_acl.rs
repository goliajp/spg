//! 9.2.0 — a user aggregate's ACL.
//!
//! PostgreSQL 18.6, measured: an aggregate's privileges are a function's —
//! EXECUTE for PUBLIC and the owner — granted with `GRANT … ON FUNCTION`
//! or `ON ALL FUNCTIONS IN SCHEMA`, shown in `pg_proc.proacl`, and asked of
//! a caller as `permission denied for aggregate ag`. Kept by oid, as a
//! view's is, so a rename or a move carries it along.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{AclItem, OidClass};

use crate::acl::list::{self, FUNCTION};
use crate::{Engine, EngineError};

const KIND: u8 = b'a';

impl Engine {
    fn aggregate_oid(&self, key: &str) -> Option<u32> {
        let cat = self.active_catalog();
        cat.aggregate(key)?;
        cat.oid_of(OidClass::Function, key)
    }

    fn aggregate_owner(&self, key: &str) -> String {
        self.active_catalog()
            .aggregate(key)
            .and_then(|a| a.owner.clone())
            .unwrap_or_else(|| String::from(crate::session::LOGIN_ROLE))
    }

    /// The list `pg_proc.proacl` shows; `None` while it is the default.
    pub(crate) fn aggregate_acl(&self, key: &str) -> Option<&[AclItem]> {
        let oid = self.aggregate_oid(key)?;
        self.active_catalog().object_acl_of(KIND, oid)
    }

    /// The privileges `roles` hold on the aggregate filed under `key`.
    pub(crate) fn aggregate_privs(&self, key: &str, roles: &BTreeSet<String>) -> u16 {
        list::held(
            self.aggregate_acl(key),
            FUNCTION,
            &self.aggregate_owner(key),
            roles,
        )
    }

    /// The refusal a call of the aggregate under `key` meets: USAGE on its
    /// schema, then EXECUTE on it. PostgreSQL names it an `aggregate` when
    /// it aggregates rows and a `function` when it runs over a window.
    pub(crate) fn aggregate_call_denied(&self, key: &str, what: &str) -> Option<String> {
        if let Some(denied) = self.usage_denied(key) {
            return Some(denied);
        }
        if self.is_superuser() {
            return None;
        }
        let roles = self.effective_users().effective_roles(self.current_role());
        (self.aggregate_privs(key, &roles) & spg_storage::priv_bits::EXECUTE == 0).then(|| {
            let name = self
                .active_catalog()
                .aggregate(key)
                .map_or(key, |a| &a.name);
            alloc::format!(
                "permission denied for {what} {}",
                spg_sql::namespace::bare_of(name)
            )
        })
    }

    /// GRANT / REVOKE on an aggregate.
    pub(crate) fn acl_apply_aggregate(
        &mut self,
        key: &str,
        change: &list::Change<'_>,
    ) -> Result<(), EngineError> {
        let Some(oid) = self.aggregate_oid(key) else {
            return Ok(());
        };
        let owner = self.aggregate_owner(key);
        let in_force = self
            .active_catalog()
            .object_acl_of(KIND, oid)
            .map_or_else(|| FUNCTION.list(&owner), <[AclItem]>::to_vec);
        let name = String::from(spg_sql::namespace::bare_of(key));
        let target = list::Target {
            kind: "function",
            name: &name,
            owner: &owner,
        };
        let Some((mask, grantor)) =
            self.grant_authority(&target, &in_force, change.mask, change.grant)?
        else {
            return Ok(());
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
        Ok(())
    }

    /// The aggregate a GRANT on `name(sig)` names, when no function does.
    pub(crate) fn aggregate_for_grant(
        &self,
        name: &str,
        sig: Option<&[String]>,
    ) -> Result<Option<String>, EngineError> {
        if let Some(types) = sig {
            return self.aggregate_key(name, types);
        }
        Ok(
            match self.active_catalog().aggregates_on_path(name).as_slice() {
                [one] => Some(one.key()),
                _ => None,
            },
        )
    }

    /// A new aggregate under `key` starts with its creator's function
    /// defaults.
    pub(crate) fn aggregate_takes_defaults(&mut self, key: &str) {
        let acl = self.initial_acl_for(b'f', key);
        if let Some(oid) = self.aggregate_oid(key) {
            self.active_catalog_mut().set_object_acl(KIND, oid, acl);
        }
    }

    /// `ALTER AGGREGATE … OWNER TO`: the list follows the owner.
    pub(crate) fn set_aggregate_owner(
        &mut self,
        name: &str,
        types: &[String],
        role: &str,
    ) -> Result<(), EngineError> {
        let key = self.aggregate_named(name, types)?;
        if let Some(oid) = self.aggregate_oid(&key)
            && let Some(acl) = self.active_catalog().object_acl_of(KIND, oid)
        {
            let mut acl: Vec<AclItem> = acl.to_vec();
            list::change_owner(&mut acl, &self.aggregate_owner(&key), role);
            self.active_catalog_mut()
                .set_object_acl(KIND, oid, Some(acl));
        }
        self.active_catalog_mut().set_aggregate_owner(&key, role);
        Ok(())
    }
}
