//! Privileges on a view's columns: `GRANT SELECT (a) ON v` lets a role
//! read `a` of the view without a privilege on the whole view, as on
//! PostgreSQL 18.6.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::AclItem;

use crate::acl::list::{self, TABLE};
use crate::{Engine, EngineError};

impl Engine {
    /// The view's columns in attribute number order.
    pub(crate) fn view_column_names(&self, key: &str) -> Vec<String> {
        crate::describe::describe_view_key_columns(self.active_catalog(), key)
            .into_iter()
            .map(|c| c.name)
            .collect()
    }

    /// What `roles` hold on each column of the view `key` itself.
    pub(crate) fn view_column_privs(&self, key: &str, roles: &BTreeSet<String>) -> Vec<u16> {
        let Some(oid) = self.view_oid(key) else {
            return Vec::new();
        };
        let cat = self.active_catalog();
        (1..=self.view_column_names(key).len())
            .map(|n| {
                let attnum = u16::try_from(n).unwrap_or(u16::MAX);
                list::held(Some(cat.view_column_acl_of(oid, attnum)), TABLE, "", roles)
            })
            .collect()
    }

    /// A GRANT or REVOKE of `mask` on the columns `written` of the view.
    pub(crate) fn acl_apply_view_columns(
        &mut self,
        key: &str,
        mask: u16,
        written: &[String],
        change: &list::Change<'_>,
    ) -> Result<(), EngineError> {
        let Some(oid) = self.view_oid(key) else {
            return Err(list::relation_missing(self.active_catalog(), key));
        };
        let names = self.view_column_names(key);
        let owner = self.view_owner(key);
        let rel = spg_sql::namespace::bare_of(key);
        for w in written {
            let Some(at) = names.iter().position(|n| n.eq_ignore_ascii_case(w)) else {
                return Err(EngineError::Unsupported(alloc::format!(
                    "column \"{w}\" of relation \"{rel}\" does not exist"
                )));
            };
            let attnum = u16::try_from(at + 1).unwrap_or(u16::MAX);
            let cat = self.active_catalog();
            // the role passes on what it may of the view or of the column
            let mut in_force: Vec<AclItem> = cat
                .object_acl_of(b'v', oid)
                .map_or_else(|| TABLE.list(&owner), <[AclItem]>::to_vec);
            in_force.extend_from_slice(cat.view_column_acl_of(oid, attnum));
            let target = list::Target {
                kind: "view",
                name: rel,
                owner: &owner,
            };
            let Some((got, grantor)) =
                self.grant_authority(&target, &in_force, mask, change.grant)?
            else {
                continue;
            };
            let mut next = self
                .active_catalog()
                .view_column_acl_of(oid, attnum)
                .to_vec();
            list::edit(
                &mut next,
                got,
                change.grantees,
                change.grant,
                change.grant_option,
                &grantor,
            );
            self.active_catalog_mut()
                .set_view_column_acl(oid, attnum, next);
        }
        Ok(())
    }

    /// Whether `roles`, without SELECT on the view `key`, may read what
    /// `read` names of it by their column grants.
    pub(crate) fn view_columns_readable(
        &self,
        key: &str,
        read: &crate::acl::ColRead,
        roles: &BTreeSet<String>,
    ) -> bool {
        let names = self.view_column_names(key);
        let privs = self.view_column_privs(key, roles);
        let can = |i: usize| {
            privs
                .get(i)
                .is_some_and(|p| p & spg_storage::priv_bits::SELECT != 0)
        };
        if read.all {
            return !names.is_empty() && (0..names.len()).all(can);
        }
        if read.cols.is_empty() {
            return (0..names.len()).any(can);
        }
        read.cols.iter().all(|c| {
            names
                .iter()
                .position(|n| n.eq_ignore_ascii_case(c))
                .is_none_or(can)
        })
    }
}

impl Engine {
    /// `has_column_privilege` / `has_any_column_privilege` on the view
    /// `key` for `role`: the view's own privilege, or the column's.
    pub(crate) fn view_column_privilege(
        &self,
        key: &str,
        role: &str,
        column: Option<&str>,
        bit: u16,
    ) -> Result<bool, String> {
        if self.view_privs(key, role).unwrap_or(0) & bit != 0 {
            return Ok(true);
        }
        let roles = self.effective_users().effective_roles(role);
        let privs = self.view_column_privs(key, &roles);
        let Some(column) = column else {
            return Ok(privs.iter().any(|p| p & bit != 0));
        };
        let names = self.view_column_names(key);
        let at = names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(column))
            .ok_or_else(|| {
                alloc::format!(
                    "column \"{column}\" of relation \"{}\" does not exist",
                    spg_sql::namespace::bare_of(key)
                )
            })?;
        Ok(privs.get(at).is_some_and(|p| p & bit != 0))
    }
}

/// `information_schema.column_privileges` rows of what is granted on the
/// columns of views.
pub(crate) fn view_column_privilege_rows(
    cat: &spg_storage::Catalog,
) -> Vec<spg_storage::Row<'static>> {
    use spg_storage::{Row, Value};
    let mut rows = Vec::new();
    for key in cat.views_all().keys() {
        let Some(oid) = cat.oid_of(spg_storage::OidClass::View, key) else {
            continue;
        };
        let names = crate::describe::describe_view_key_columns(cat, key);
        let nsp = String::from(cat.listed_schema(key));
        let rel = String::from(spg_sql::namespace::bare_of(key));
        for (i, col) in names.iter().enumerate() {
            let attnum = u16::try_from(i + 1).unwrap_or(u16::MAX);
            for a in cat.view_column_acl_of(oid, attnum) {
                for bit in crate::acl::priv_iter(a.privs & !spg_storage::priv_bits::MAINTAIN) {
                    let grantee = if a.grantee.is_empty() {
                        String::from("PUBLIC")
                    } else {
                        a.grantee.clone()
                    };
                    let grantable = if a.grantable & bit != 0 { "YES" } else { "NO" };
                    rows.push(Row::new(alloc::vec![
                        Value::text(a.grantor.clone()),
                        Value::text(grantee),
                        Value::text(String::from("app")),
                        Value::text(nsp.clone()),
                        Value::text(rel.clone()),
                        Value::text(col.name.clone()),
                        Value::text(String::from(crate::acl::priv_word(bit))),
                        Value::text(String::from(grantable)),
                    ]));
                }
            }
        }
    }
    rows
}
