//! What an owner change does to an ACL, and `REASSIGN OWNED`'s pass over
//! every list of the objects a role owns.
//!
//! PostgreSQL keeps the owner in an object's ACL — its own entry, and as
//! the grantor of what it granted — so moving an object to another owner
//! rewrites the list; a list left naming the old owner keeps that role
//! from being dropped.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{AclItem, Catalog, NonTableKind, OidClass};

/// An ACL's old owner replaced by the new one, as grantee and as grantor,
/// with entries that now coincide merged.
pub fn acl_new_owner(acl: &mut Vec<AclItem>, old: &str, new: &str) {
    for a in acl.iter_mut() {
        if a.grantee.eq_ignore_ascii_case(old) {
            a.grantee = String::from(new);
        }
        if a.grantor.eq_ignore_ascii_case(old) {
            a.grantor = String::from(new);
        }
    }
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
}

impl Catalog {
    /// The lists of everything `old` owns, rewritten for `new` as an owner
    /// change rewrites them; called before the owners themselves change.
    pub(crate) fn reassign_owned_acls(&mut self, old: &str, new: &str) {
        let owned = |o: Option<&str>| o == Some(old);
        let here = self.names().database.clone();
        let in_scope = |key: &str| spg_sql::namespace::database_of(key) == here.as_deref();
        let tables: Vec<String> = self
            .tables
            .iter()
            .filter(|t| in_scope(&t.schema.name) && owned(t.schema.owner.as_deref()))
            .map(|t| t.schema.name.clone())
            .collect();
        for key in tables {
            if let Some(t) = self.get_by_key_mut(&key) {
                let s = t.schema_mut();
                if let Some(a) = &mut s.acl {
                    acl_new_owner(a, old, new);
                }
                for c in &mut s.columns {
                    acl_new_owner(&mut c.acl, old, new);
                }
            }
        }
        let mine = |f: &crate::FunctionDef| in_scope(&f.name) && owned(f.owner.as_deref());
        if self.functions.values().any(mine) {
            for f in self.functions.make_mut().values_mut() {
                let mine = mine(f);
                if let Some(a) = f.acl.as_mut().filter(|_| mine) {
                    acl_new_owner(a, old, new);
                }
            }
        }
        let sequences: Vec<String> = self
            .sequences
            .iter()
            .filter(|(k, d)| in_scope(k) && owned(d.owner.as_deref()))
            .map(|(k, _)| k.clone())
            .collect();
        for key in sequences {
            self.mark_nontable_dirty(NonTableKind::Sequence, &key);
            if let Some(a) = self
                .sequences
                .make_mut()
                .get_mut(&key)
                .and_then(|d| d.acl.as_mut())
            {
                acl_new_owner(a, old, new);
            }
        }
        let mut by_oid: Vec<(u8, u32)> = self
            .aggregates
            .iter()
            .filter(|(k, d)| in_scope(k) && owned(d.owner.as_deref()))
            .filter_map(|(k, _)| self.oid_of(OidClass::Function, k))
            .map(|oid| (b'a', oid))
            .collect();
        let objects: Vec<(NonTableKind, String)> = self
            .object_owners
            .iter()
            .filter(|((kind, name), o)| *o == old && self.owner_row_here(*kind, name))
            .map(|(k, _)| k.clone())
            .collect();
        for (kind, name) in objects {
            match kind {
                NonTableKind::View => {
                    by_oid.extend(self.oid_of(OidClass::View, &name).map(|o| (b'v', o)));
                }
                NonTableKind::EnumType | NonTableKind::CompositeType | NonTableKind::DomainType => {
                    by_oid.extend(self.oid_of(OidClass::Type, &name).map(|o| (b'T', o)));
                }
                NonTableKind::Schema => {
                    if let Some(a) = self.schema_acls.make_mut().get_mut(&name) {
                        acl_new_owner(a, old, new);
                    }
                }
                NonTableKind::Database => {
                    if let Some(a) = self.database_acl.make_mut().as_mut() {
                        acl_new_owner(a, old, new);
                    }
                }
                _ => {}
            }
        }
        let views: Vec<u32> = by_oid
            .iter()
            .filter(|(k, _)| *k == b'v')
            .map(|(_, o)| *o)
            .collect();
        for key in by_oid {
            if let Some(a) = self.object_acls.make_mut().get_mut(&key) {
                acl_new_owner(a, old, new);
            }
        }
        self.edit_view_column_acls(|oid, a| {
            if views.contains(&oid) {
                acl_new_owner(a, old, new);
            }
        });
    }
}
