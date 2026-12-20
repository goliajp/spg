//! What a MySQL session's account holds on the relations a listing names.
//! MySQL 9.7.4, measured: SHOW TABLES and the `information_schema` views
//! of tables, keys and constraints name a relation to an account holding
//! any privilege on it or on a column of it, and the views of columns a
//! column it may read, write or reference.
//!
//! A relation is asked for by the key it is stored under. Its name, looked
//! up as the session looks names up, can reach another one: the session's
//! own database's, or a temporary table in front of it.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::OnceCell;

use spg_storage::{AclItem, Catalog, NonTableKind, OidClass, priv_bits};

use crate::Engine;
use crate::acl::{column_privs, list, privs_of_roles};
use crate::role_directory::RoleDirectory;

const ON_COLUMNS: u16 =
    priv_bits::SELECT | priv_bits::INSERT | priv_bits::UPDATE | priv_bits::REFERENCES;

pub(crate) struct Held<'a> {
    engine: &'a Engine,
    roles: BTreeSet<String>,
    /// What it holds on every relation there is.
    everywhere: u16,
    /// Made once, at the first view: it reads every owner there is.
    directory: OnceCell<RoleDirectory>,
}

impl Engine {
    pub(crate) fn mysql_held(&self) -> Held<'_> {
        let roles = self.effective_users().effective_roles(self.current_role());
        let everywhere = if self.is_superuser() {
            priv_bits::ALL
        } else {
            self.coarse_tier_privs() | crate::predefined_roles::table_privs(&roles)
        };
        Held {
            engine: self,
            roles,
            everywhere,
            directory: OnceCell::new(),
        }
    }

    /// Every privilege the session's role holds on the table or view a
    /// client calls `name`, or on a column of it; `None` for neither.
    pub(crate) fn mysql_relation_privs(&self, name: &str) -> Option<u16> {
        let cat = self.active_catalog();
        let table = cat.get(name).map(|t| &t.schema().name);
        let key = table.or_else(|| Some(&cat.view(name)?.name))?;
        let held = self.mysql_held();
        Some(held.relation(key) | held.on_columns(key))
    }
}

impl Held<'_> {
    /// Whether a listing names the relation stored under `key`.
    pub(crate) fn lists(&self, key: &str) -> bool {
        self.everywhere != 0 || self.relation(key) != 0 || self.on_columns(key) != 0
    }

    /// The tables of `cat`'s database a listing names, by key.
    pub(crate) fn tables(&self, cat: &Catalog) -> Vec<String> {
        let mut keys = cat.visible_relation_keys();
        keys.retain(|key| self.lists(key));
        keys
    }

    /// The views of `cat`'s database a listing names, by key.
    pub(crate) fn views<'c>(&self, cat: &'c Catalog) -> impl Iterator<Item = &'c String> {
        (cat.views_all().keys()).filter(|key| cat.in_current_database(key) && self.lists(key))
    }

    /// Whether a listing names the column at a position of the relation
    /// stored under `key`.
    pub(crate) fn lists_column(&self, key: &str) -> impl Fn(usize) -> bool {
        let cat = self.engine.active_catalog();
        let whole = if self.everywhere & ON_COLUMNS != 0 {
            self.everywhere
        } else {
            self.relation(key)
        };
        let table = cat.get_by_key(key).map(|t| &t.schema().columns);
        let view = cat.oid_of(OidClass::View, key);
        move |at| {
            let held = match (table, view) {
                (Some(columns), _) => columns.get(at).map_or(0, |c| column_privs(c, &self.roles)),
                (None, Some(oid)) => u16::try_from(at + 1)
                    .map_or(0, |n| self.of_roles(cat.view_column_acl_of(oid, n))),
                (None, None) => 0,
            };
            (whole | held) & ON_COLUMNS != 0
        }
    }

    /// Held on the relation as a whole.
    fn relation(&self, key: &str) -> u16 {
        if self.everywhere == priv_bits::ALL {
            return self.everywhere;
        }
        let cat = self.engine.active_catalog();
        let granted = if let Some(table) = cat.get_by_key(key) {
            let schema = table.schema();
            privs_of_roles(schema, self.engine.table_owner(schema), &self.roles)
        } else if let Some(oid) = cat.oid_of(OidClass::View, key) {
            let directory = (self.directory).get_or_init(|| RoleDirectory::of(self.engine));
            let owner = directory.owner_name(cat.object_owner(NonTableKind::View, key));
            list::held(
                cat.object_acl_of(b'v', oid),
                list::TABLE,
                owner,
                &self.roles,
            )
        } else {
            return 0;
        };
        granted | self.everywhere
    }

    /// Held on some column of the relation by itself.
    fn on_columns(&self, key: &str) -> u16 {
        let cat = self.engine.active_catalog();
        if let Some(table) = cat.get_by_key(key) {
            let columns = table.schema().columns.iter();
            return columns.fold(0, |held, c| held | column_privs(c, &self.roles));
        }
        cat.oid_of(OidClass::View, key)
            .map_or(0, |oid| self.of_roles(cat.view_column_grants(oid)))
    }

    fn of_roles<'g>(&self, grants: impl IntoIterator<Item = &'g AclItem>) -> u16 {
        let mine = |a: &&AclItem| {
            a.grantee.is_empty() || (self.roles.iter()).any(|r| a.grantee.eq_ignore_ascii_case(r))
        };
        grants.into_iter().filter(mine).fold(0, |h, a| h | a.privs)
    }
}
