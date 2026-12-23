//! 9.2.0 — a view's ACL.
//!
//! PostgreSQL 18.6, measured: a view's privileges are a table's — the
//! owner everything, PUBLIC nothing — granted with `GRANT … ON [TABLE] v`
//! and shown in `pg_class.relacl`. Reading a view needs SELECT on the view;
//! what the view itself reads is checked as the view's owner.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{AclItem, OidClass};

use crate::acl::list::{self, TABLE};
use crate::bind_names::BaseOrder;
use crate::role_directory::RoleDirectory;
use crate::{Engine, EngineError};

/// Set while CREATE VIEW runs the body to learn its columns: PostgreSQL
/// checks no privilege there, a view's reads being checked as its owner
/// when it is read.
const DEFINING_VIEW_KEY: &str = "__spg_defining_view";

impl Engine {
    pub(crate) fn defining_view(&self) -> bool {
        self.sess().session_params.contains_key(DEFINING_VIEW_KEY)
    }

    /// `f`, a look at a view body being defined, unchecked by privilege.
    pub(crate) fn while_defining_view<T>(
        &mut self,
        f: impl FnOnce(&Self) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        let key = String::from(DEFINING_VIEW_KEY);
        self.sess_mut()
            .session_params
            .insert(key.clone(), String::new());
        let out = f(self);
        self.sess_mut().session_params.remove(&key);
        out
    }

    /// The oid of the view filed under `key`, when there is one.
    pub(crate) fn view_oid(&self, key: &str) -> Option<u32> {
        // a key first: a bare one is public's, wherever the path points
        let cat = self.active_catalog();
        let by_key = cat
            .views_all()
            .contains_key(key)
            .then(|| cat.oid_of(OidClass::View, key));
        by_key.unwrap_or_else(|| cat.oid_of(OidClass::View, &cat.view(key)?.name))
    }

    /// The role a view's reads are checked as: its owner.
    pub(crate) fn view_owner(&self, key: &str) -> String {
        let owner = self
            .active_catalog()
            .object_owner(spg_storage::NonTableKind::View, key);
        String::from(RoleDirectory::of(self).owner_name(owner))
    }

    /// The privileges `role` holds on the view `key`; `None` for no view.
    pub(crate) fn view_privs(&self, key: &str, role: &str) -> Option<u16> {
        let oid = self.view_oid(key)?;
        let roles = self.effective_users().effective_roles(role);
        let acl = self.active_catalog().object_acl_of(b'v', oid);
        Some(list::held(acl, TABLE, &self.view_owner(key), &roles))
    }

    /// `GRANT | REVOKE` of table privileges on the view `key`.
    pub(crate) fn acl_apply_view(
        &mut self,
        key: &str,
        change: &list::Change<'_>,
    ) -> Result<(), EngineError> {
        let Some(oid) = self.view_oid(key) else {
            return Err(list::relation_missing(self.active_catalog(), key));
        };
        let owner = self.view_owner(key);
        let in_force = self
            .active_catalog()
            .object_acl_of(b'v', oid)
            .map_or_else(|| TABLE.list(&owner), <[AclItem]>::to_vec);
        let target = list::Target {
            kind: "view",
            name: spg_sql::namespace::bare_of(key),
            owner: &owner,
        };
        let (mask, grantor) =
            self.grant_authority(&target, &in_force, change.mask, change.grant)?;
        let mut next = in_force;
        list::edit(
            &mut next,
            mask,
            change.grantees,
            change.grant,
            change.grant_option,
            &grantor,
            change.cascade,
        )?;
        self.active_catalog_mut()
            .set_object_acl(b'v', oid, Some(next));
        Ok(())
    }

    /// A new view under `key` starts with its creator's table defaults.
    pub(crate) fn view_takes_defaults(&mut self, key: &str) {
        let Some(acl) = self.initial_acl_for(b'r', key) else {
            return;
        };
        if let Some(oid) = self.view_oid(key) {
            self.active_catalog_mut()
                .set_object_acl(b'v', oid, Some(acl));
        }
    }

    /// `ALTER VIEW … OWNER TO`, before the owner changes: the list follows.
    pub(crate) fn view_acl_new_owner(&mut self, key: &str, new: &str) {
        let Some(oid) = self.view_oid(key) else {
            return;
        };
        let old = self.view_owner(key);
        for attnum in 1..=u16::try_from(self.view_column_names(key).len()).unwrap_or(0) {
            let mut acl = self
                .active_catalog()
                .view_column_acl_of(oid, attnum)
                .to_vec();
            if !acl.is_empty() {
                list::change_owner(&mut acl, &old, new);
                self.active_catalog_mut()
                    .set_view_column_acl(oid, attnum, acl);
            }
        }
        let Some(acl) = self.active_catalog().object_acl_of(b'v', oid) else {
            return;
        };
        let mut acl: Vec<AclItem> = acl.to_vec();
        list::change_owner(&mut acl, &self.view_owner(key), new);
        self.active_catalog_mut()
            .set_object_acl(b'v', oid, Some(acl));
    }
}

/// PostgreSQL's refusal for a view, named as written.
pub(crate) fn view_denied(key: &str) -> EngineError {
    EngineError::Unsupported(alloc::format!(
        "permission denied for view {}",
        spg_sql::namespace::bare_of(key)
    ))
}

impl Engine {
    /// What the view `key` reads, checked as its owner — or, for a
    /// `security_invoker` view, as `reader`: a no-op for anything else.
    pub(crate) fn check_view_body(
        &self,
        key: &str,
        reader: Option<&str>,
    ) -> Result<(), EngineError> {
        let Some(view) = self.active_catalog().view(key) else {
            return Ok(());
        };
        let parsed = spg_sql::parser::parse_stored_statement(&view.body).map_err(|e| {
            EngineError::Unsupported(alloc::format!("view {key:?} body re-parse failed: {e}"))
        })?;
        let spg_sql::ast::Statement::Select(body) = parsed else {
            return Ok(());
        };
        if self.view_is_security_invoker(key) {
            return self.acl_check_select_as(&body, reader);
        }
        let owner = self.view_owner(key);
        self.acl_check_select_as(&body, Some(&owner))
    }
}

/// A view's recorded owner and its list, when `key` is a view.
pub(crate) fn view_owner_and_acl(
    cat: &spg_storage::Catalog,
    key: &str,
) -> Option<(Option<String>, Option<Vec<AclItem>>)> {
    cat.view(key)?;
    let owner = cat
        .object_owner(spg_storage::NonTableKind::View, key)
        .map(String::from);
    let acl = cat
        .oid_of(OidClass::View, key)
        .and_then(|o| cat.object_acl_of(b'v', o))
        .map(<[AclItem]>::to_vec);
    Some((owner, acl))
}

impl Engine {
    /// A write of `wanted` through the view `key`: the writer must hold it
    /// on the view, and each view's owner on the relation that view writes
    /// into, down to the table.
    pub(crate) fn require_view_write(
        &self,
        key: &str,
        wanted: u16,
        order: BaseOrder,
    ) -> Result<(), EngineError> {
        self.view_write_as(key, wanted, order, None)
    }

    fn view_write_as(
        &self,
        key: &str,
        wanted: u16,
        mut order: BaseOrder,
        mut role: Option<String>,
    ) -> Result<(), EngineError> {
        let catalog = self.active_catalog();
        let mut rel = String::from(key);
        loop {
            let view = catalog.view(&rel);
            let name = view.map_or(rel.as_str(), |definition| definition.name.as_str());
            if !self.acl_holds_as(name, wanted, role.as_deref()) {
                return Err(self.relation_denied(name, wanted));
            }
            let Some(view) = view else {
                return Ok(());
            };
            let Ok(spg_sql::ast::Statement::Select(body)) =
                spg_sql::parser::parse_stored_statement(&view.body)
            else {
                return Ok(());
            };
            let Some(from) = &body.from else {
                return Ok(());
            };
            if !self.view_is_security_invoker(name) {
                role = Some(self.view_owner(name));
            }
            rel = crate::bind_names::written_key(
                catalog,
                from.primary.name.clone(),
                from.primary.qualified,
            );
            // an older release's statement may write another relation than
            // the lookup of today finds: its owner needs the right there too
            if crate::replay_mode::older_release() {
                let (real, below) = crate::bind_names::view_base(catalog, &from.primary, order);
                if real != rel {
                    self.view_write_as(&real, wanted, below, role.clone())?;
                }
                order = below;
            }
        }
    }

    /// The view an INSERT, UPDATE or DELETE writes through, and how.
    pub(crate) fn view_write_target<'s>(
        &self,
        stmt: &'s spg_sql::ast::Statement,
    ) -> Option<(&'s str, u16, BaseOrder)> {
        use spg_sql::ast::Statement as S;
        use spg_storage::priv_bits as P;
        let (table, wanted, order) = match stmt {
            S::Insert(i) => (i.table.as_str(), P::INSERT, BaseOrder::of_insert(i)),
            S::Update(u) => (u.table.as_str(), P::UPDATE, BaseOrder::ViewFirst),
            S::Delete(d) => (d.table.as_str(), P::DELETE, BaseOrder::ViewFirst),
            _ => return None,
        };
        let order = self.base_order(order);
        self.view_oid(table).map(|_| (table, wanted, order))
    }
}

#[cfg(test)]
mod tests {
    use crate::Engine;

    /// A dropped view's list and options go with it: nothing in SQL can
    /// reach the old oid, so only the catalog shows what was left behind.
    #[test]
    fn a_dropped_view_leaves_no_list() {
        let mut e = Engine::new();
        e.execute("CREATE ROLE r").unwrap();
        e.execute("CREATE TABLE t (a int)").unwrap();
        e.execute("CREATE VIEW v WITH (security_invoker) AS SELECT a FROM t")
            .unwrap();
        e.execute("GRANT SELECT ON v TO r").unwrap();
        let oid = e.view_oid("v").expect("the view has an oid");
        assert!(e.active_catalog().object_acl_of(b'v', oid).is_some());
        assert_eq!(e.active_catalog().view_options_of(oid).len(), 1);
        e.execute("DROP VIEW v").unwrap();
        assert_eq!(e.active_catalog().object_acl_of(b'v', oid), None);
        assert_eq!(e.active_catalog().view_options_of(oid).len(), 0);
    }
}
