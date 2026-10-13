//! Every privilege granted to a role taken back, as `DROP OWNED BY`
//! revokes them: on relations and their columns, sequences, functions,
//! schemas, the database, types and views, and the default privileges the
//! role holds or set.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{AclItem, Catalog, NonTableKind};

fn granted(items: &[AclItem], role: &str) -> bool {
    items.iter().any(|a| a.grantee == role)
}

fn revoke(items: &mut Vec<AclItem>, role: &str) {
    items.retain(|a| a.grantee != role);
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
                s.acl.as_deref().is_some_and(|a| granted(a, role))
                    || s.columns.iter().any(|c| granted(&c.acl, role))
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
        if self
            .functions
            .values()
            .any(|f| f.acl.as_deref().is_some_and(|a| granted(a, role)))
        {
            for f in self.functions.make_mut().values_mut() {
                if let Some(a) = &mut f.acl {
                    revoke(a, role);
                }
            }
        }
        let sequences: Vec<String> = self
            .sequences
            .iter()
            .filter(|(_, d)| d.acl.as_deref().is_some_and(|a| granted(a, role)))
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
        if self.schema_acls.values().any(|a| granted(a, role)) {
            for a in self.schema_acls.make_mut().values_mut() {
                revoke(a, role);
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
        if self.object_acls.values().any(|a| granted(a, role)) {
            for a in self.object_acls.make_mut().values_mut() {
                revoke(a, role);
            }
        }
        self.edit_view_column_acls(|_, a| revoke(a, role));
        self.view_column_acls
            .make_mut()
            .retain(|_, a| !a.is_empty());
        if self
            .default_acls
            .iter()
            .any(|((owner, _, _), a)| owner == role || granted(a, role))
        {
            let acls = self.default_acls.make_mut();
            acls.retain(|(owner, _, _), _| owner != role);
            for a in acls.values_mut() {
                revoke(a, role);
            }
        }
    }
}
