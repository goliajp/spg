//! A role renamed, everywhere the catalog holds its name.
//!
//! PostgreSQL refers to a role by oid, so `ALTER ROLE … RENAME TO` changes
//! one row there. Here owners, grants, policies and per-role settings hold
//! the name, and each is rewritten; an owner missed would surface as a
//! role of the old name nobody declared. `REASSIGN OWNED` walks the same
//! places for owners alone.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::database_of;

use crate::{AclItem, Catalog, NonTableKind, TableSchema};

fn rename(name: &mut String, old: &str, new: &str) -> bool {
    let hit = name == old;
    if hit {
        *name = String::from(new);
    }
    hit
}

fn rename_owner(owner: &mut Option<String>, old: &str, new: &str) -> bool {
    owner.as_mut().is_some_and(|o| rename(o, old, new))
}

fn rename_acl(items: &mut [AclItem], old: &str, new: &str) -> bool {
    let mut hit = false;
    for a in items {
        hit |= rename(&mut a.grantee, old, new);
        hit |= rename(&mut a.grantor, old, new);
    }
    hit
}

fn acl_names(items: &[AclItem], old: &str) -> bool {
    items.iter().any(|a| a.grantee == old || a.grantor == old)
}

fn table_names(s: &TableSchema, old: &str) -> bool {
    s.owner.as_deref() == Some(old)
        || s.acl.as_deref().is_some_and(|a| acl_names(a, old))
        || s.columns.iter().any(|c| acl_names(&c.acl, old))
        || s.policies.iter().any(|p| p.roles.iter().any(|r| r == old))
}

impl Catalog {
    /// Every reference to role `old` now names `new`.
    pub fn rename_role_references(&mut self, old: &str, new: &str) {
        self.retarget_role(old, new, true);
    }

    /// `REASSIGN OWNED BY old TO new`: what `old` owns in the session's
    /// database, and the databases it owns, `new` owns; its grants and
    /// policies stay `old`'s.
    pub fn reassign_owned(&mut self, old: &str, new: &str) {
        self.reassign_owned_acls(old, new);
        self.retarget_role(old, new, false);
    }

    /// Whether an owner row is of an object of the session's database, or
    /// of one every database shares.
    pub(crate) fn owner_row_here(&self, kind: NonTableKind, name: &str) -> bool {
        match kind {
            NonTableKind::Database | NonTableKind::Subscription => true,
            NonTableKind::Schema
            | NonTableKind::Extension
            | NonTableKind::Publication
            | NonTableKind::LargeObject => self.local_name(name).is_some(),
            _ => self.in_current_database(name),
        }
    }

    /// Owners of `old` become `new`, and with `grants` every grant and
    /// policy naming it too; without, in the session's database alone.
    fn retarget_role(&mut self, old: &str, new: &str, grants: bool) {
        let here = self.names().database.clone();
        let in_scope = |key: &str| grants || database_of(key) == here.as_deref();
        let tables: Vec<String> = self
            .tables
            .iter()
            .filter(|t| in_scope(&t.schema.name) && table_names(&t.schema, old))
            .map(|t| t.schema.name.clone())
            .collect();
        for key in tables {
            let Some(t) = self.get_by_key_mut(&key) else {
                continue;
            };
            let s = t.schema_mut();
            rename_owner(&mut s.owner, old, new);
            if !grants {
                continue;
            }
            if let Some(a) = &mut s.acl {
                rename_acl(a, old, new);
            }
            for c in &mut s.columns {
                rename_acl(&mut c.acl, old, new);
            }
            for p in &mut s.policies {
                for r in &mut p.roles {
                    rename(r, old, new);
                }
            }
        }
        if self.functions.values().any(|f| {
            in_scope(&f.name)
                && (f.owner.as_deref() == Some(old)
                    || f.acl.as_deref().is_some_and(|a| acl_names(a, old)))
        }) {
            for f in (self.functions.make_mut().values_mut()).filter(|f| in_scope(&f.name)) {
                rename_owner(&mut f.owner, old, new);
                if let Some(a) = f.acl.as_mut().filter(|_| grants) {
                    rename_acl(a, old, new);
                }
            }
        }
        let sequences: Vec<String> = self
            .sequences
            .iter()
            .filter(|(k, d)| {
                in_scope(k)
                    && (d.owner.as_deref() == Some(old)
                        || d.acl.as_deref().is_some_and(|a| acl_names(a, old)))
            })
            .map(|(k, _)| k.clone())
            .collect();
        for key in sequences {
            self.mark_nontable_dirty(NonTableKind::Sequence, &key);
            if let Some(d) = self.sequences.make_mut().get_mut(&key) {
                rename_owner(&mut d.owner, old, new);
                if let Some(a) = d.acl.as_mut().filter(|_| grants) {
                    rename_acl(a, old, new);
                }
            }
        }
        if (self.aggregates.iter()).any(|(k, d)| in_scope(k) && d.owner.as_deref() == Some(old)) {
            for (_, d) in (self.aggregates.make_mut().iter_mut()).filter(|(k, _)| in_scope(k)) {
                rename_owner(&mut d.owner, old, new);
            }
        }
        if (self.conversions.iter()).any(|(k, d)| in_scope(k) && d.owner.as_deref() == Some(old)) {
            for (_, d) in (self.conversions.make_mut().iter_mut()).filter(|(k, _)| in_scope(k)) {
                rename_owner(&mut d.owner, old, new);
            }
        }
        if (self.collations.iter()).any(|(k, d)| in_scope(k) && d.owner.as_deref() == Some(old)) {
            for (_, d) in (self.collations.make_mut().iter_mut()).filter(|(k, _)| in_scope(k)) {
                rename_owner(&mut d.owner, old, new);
            }
        }
        if (self.ts_configs.iter()).any(|(k, d)| in_scope(k) && d.owner.as_deref() == Some(old)) {
            for (_, d) in (self.ts_configs.make_mut().iter_mut()).filter(|(k, _)| in_scope(k)) {
                rename_owner(&mut d.owner, old, new);
            }
        }
        let owned: Vec<(NonTableKind, String)> = self
            .object_owners
            .iter()
            .filter(|((kind, name), o)| *o == old && (grants || self.owner_row_here(*kind, name)))
            .map(|(k, _)| k.clone())
            .collect();
        for (kind, name) in owned {
            self.set_object_owner(kind, &name, new);
        }
        if !grants {
            return;
        }
        if self.object_acls.values().any(|a| acl_names(a, old)) {
            for a in self.object_acls.make_mut().values_mut() {
                rename_acl(a, old, new);
            }
        }
        self.edit_builtin_acls(false, |a| {
            rename_acl(a, old, new);
        });
        self.edit_view_column_acls(|_, a| {
            rename_acl(a, old, new);
        });
        if self
            .default_acls
            .iter()
            .any(|((o, _, _), a)| o == old || acl_names(a, old))
        {
            let all = core::mem::take(self.default_acls.make_mut());
            for ((mut owner, schema, kind), mut acl) in all {
                rename(&mut owner, old, new);
                rename_acl(&mut acl, old, new);
                self.default_acls
                    .make_mut()
                    .insert((owner, schema, kind), acl);
            }
        }
        if self.schema_acls.values().any(|a| acl_names(a, old)) {
            for a in self.schema_acls.make_mut().values_mut() {
                rename_acl(a, old, new);
            }
        }
        if self
            .database_acl
            .as_deref()
            .is_some_and(|a| acl_names(a, old))
            && let Some(a) = self.database_acl.make_mut()
        {
            rename_acl(a, old, new);
        }
        if self.db_role_settings.keys().any(|(_, r)| r == old) {
            let all = core::mem::take(self.db_role_settings.make_mut());
            for ((db, mut role), settings) in all {
                rename(&mut role, old, new);
                self.db_role_settings
                    .make_mut()
                    .insert((db, role), settings);
            }
        }
    }
}
