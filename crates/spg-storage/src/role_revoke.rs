//! Every privilege granted to a role taken back, as `DROP OWNED BY`
//! revokes them: on the session database's relations and their columns,
//! sequences, functions, schemas, types and views, and the default
//! privileges the role holds or set there; on the databases themselves,
//! which every database shares. Another database's objects keep theirs.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use crate::{AclItem, Catalog, NonTableKind, OidClass};

fn granted(items: &[AclItem], role: &str) -> bool {
    items.iter().any(|a| a.grantee == role)
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// What `DROP OWNED` takes from a list: what its owner granted `role`, as
/// the owner's `REVOKE ALL … CASCADE`. Every grantor but the owner holds a
/// grant option in the list, so the owner is a grantor holding none; what
/// another role granted `role` stays.
fn revoke(items: &mut Vec<AclItem>, role: &str) {
    let passes =
        |acl: &[AclItem], g: &str| acl.iter().any(|a| same(&a.grantee, g) && a.grantable != 0);
    let owners: Vec<String> = (items.iter())
        .filter(|a| a.grantee == role && !passes(items, &a.grantor))
        .map(|a| a.grantor.clone())
        .collect();
    for owner in owners {
        acl_revoke(items, role, &owner, u16::MAX, false);
    }
}

/// Take `mask` (only its grant option, `option_only`) from what `grantee`
/// holds from `grantor`, then what `grantee` granted on an option it no
/// longer holds from anyone; whether there was any such dependent privilege.
pub fn acl_revoke(
    acl: &mut Vec<AclItem>,
    grantee: &str,
    grantor: &str,
    mask: u16,
    option_only: bool,
) -> bool {
    if let Some(i) =
        (acl.iter()).position(|a| same(&a.grantee, grantee) && same(&a.grantor, grantor))
    {
        acl[i].grantable &= !mask;
        if !option_only {
            acl[i].privs &= !mask;
        }
        if acl[i].privs == 0 {
            acl.remove(i);
        }
    }
    let still = (acl.iter())
        .filter(|a| same(&a.grantee, grantee))
        .fold(0, |held, a| held | a.grantable);
    let lost = mask & !still;
    // an owner's own entry is self-granted, and the owner can always grant
    if grantee.is_empty() || lost == 0 || same(grantee, grantor) {
        return false;
    }
    let dependents: Vec<String> = (acl.iter())
        .filter(|a| same(&a.grantor, grantee) && a.privs & lost != 0)
        .map(|a| a.grantee.clone())
        .collect();
    for d in &dependents {
        acl_revoke(acl, d, grantee, lost, false);
    }
    !dependents.is_empty()
}

impl Catalog {
    /// Drop every ACL entry granting `role` anything, and the default
    /// privileges `role` set.
    pub fn revoke_role_grants(&mut self, role: &str) {
        let tables: Vec<String> = self
            .tables
            .iter()
            .filter(|t| {
                let s = &t.schema;
                self.in_current_database(&s.name)
                    && (s.acl.as_deref().is_some_and(|a| granted(a, role))
                        || s.columns.iter().any(|c| granted(&c.acl, role)))
            })
            .map(|t| t.schema.name.clone())
            .collect();
        for key in tables {
            if let Some(t) = self.get_by_key_mut(&key) {
                let s = t.schema_mut();
                if let Some(a) = &mut s.acl {
                    revoke(a, role);
                }
                for c in &mut s.columns {
                    revoke(&mut c.acl, role);
                }
            }
        }
        let here = self.names().database.clone();
        let in_here = |key: &str| spg_sql::namespace::database_of(key) == here.as_deref();
        if (self.functions.values())
            .any(|f| in_here(&f.name) && f.acl.as_deref().is_some_and(|a| granted(a, role)))
        {
            for f in self.functions.make_mut().values_mut() {
                if let Some(a) = f.acl.as_mut().filter(|_| in_here(&f.name)) {
                    revoke(a, role);
                }
            }
        }
        let sequences: Vec<String> = self
            .sequences
            .iter()
            .filter(|(k, d)| in_here(k) && d.acl.as_deref().is_some_and(|a| granted(a, role)))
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
                revoke(a, role);
            }
        }
        if (self.schema_acls.iter()).any(|(k, a)| self.local_name(k).is_some() && granted(a, role))
        {
            let keys: Vec<String> = (self.schema_acls.keys())
                .filter(|k| self.local_name(k).is_some())
                .cloned()
                .collect();
            for k in keys {
                if let Some(a) = self.schema_acls.make_mut().get_mut(&k) {
                    revoke(a, role);
                }
            }
        }
        if self
            .database_acl
            .as_deref()
            .is_some_and(|a| granted(a, role))
            && let Some(a) = self.database_acl.make_mut()
        {
            revoke(a, role);
        }
        let elsewhere = self.objects_elsewhere();
        if self.object_acls.values().any(|a| granted(a, role)) {
            for (k, a) in self.object_acls.make_mut().iter_mut() {
                if !elsewhere.contains(k) {
                    revoke(a, role);
                }
            }
        }
        self.edit_builtin_acls(true, |a| revoke(a, role));
        self.edit_view_column_acls(|oid, a| {
            if !elsewhere.contains(&(b'v', oid)) {
                revoke(a, role);
            }
        });
        self.view_column_acls
            .make_mut()
            .retain(|_, a| !a.is_empty());
        let mine = |(owner, schema, _): &(String, String, u8)| {
            owner == role && self.local_name(schema).is_some()
        };
        let here: Vec<_> = (self.default_acls.keys())
            .filter(|(_, schema, _)| self.local_name(schema).is_some())
            .cloned()
            .collect();
        if (self.default_acls.iter())
            .any(|(k, a)| here.contains(k) && (mine(k) || granted(a, role)))
        {
            let gone: Vec<_> = here.iter().filter(|k| mine(k)).cloned().collect();
            let acls = self.default_acls.make_mut();
            for k in &here {
                if gone.contains(k) {
                    acls.remove(k);
                } else if let Some(a) = acls.get_mut(k) {
                    revoke(a, role);
                }
            }
        }
    }

    /// The views, types and aggregates another database made, as their ACLs
    /// are filed: by kind and number.
    fn objects_elsewhere(&self) -> BTreeSet<(u8, u32)> {
        let elsewhere = |k: &String| !self.in_current_database(k);
        let mut out = BTreeSet::new();
        for k in self.views_all().keys().filter(|k| elsewhere(k)) {
            out.extend(self.oid_of(OidClass::View, k).map(|o| (b'v', o)));
        }
        let types = (self.enum_types.keys())
            .chain(self.domain_types.keys())
            .chain(self.composite_types.keys());
        for k in types.filter(|k| elsewhere(k)) {
            out.extend(self.oid_of(OidClass::Type, k).map(|o| (b'T', o)));
        }
        for a in self.aggregates.values().filter(|a| elsewhere(&a.name)) {
            out.extend(self.oid_of(OidClass::Function, &a.key()).map(|o| (b'a', o)));
        }
        out
    }
}
