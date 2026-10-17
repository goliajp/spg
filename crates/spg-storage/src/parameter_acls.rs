//! Each configuration parameter's ACL (`pg_parameter_acl`), by its
//! lower-case name: numbered when first granted on, and gone, number and
//! all, when it returns to the default.

use alloc::vec::Vec;

use crate::{AclItem, Catalog, OidClass};

/// The object-ACL kind a parameter's list is kept under.
const KIND: u8 = b'P';

impl Catalog {
    /// The list of the parameter `name` (lower case); `None` for the default.
    #[must_use]
    pub fn parameter_acl(&self, name: &str) -> Option<&[AclItem]> {
        let oid = self.oid_of(OidClass::ParameterAcl, name)?;
        self.object_acl_of(KIND, oid)
    }

    /// Replace the list of the parameter `name`; `None` returns it to the
    /// default and drops its number.
    pub fn set_parameter_acl(&mut self, name: &str, acl: Option<Vec<AclItem>>) {
        let oid = self.oid_of(OidClass::ParameterAcl, name);
        match (acl, oid) {
            (Some(a), Some(oid)) => self.set_object_acl(KIND, oid, Some(a)),
            (Some(a), None) => {
                let oid = self.assign_oid(OidClass::ParameterAcl, name);
                self.set_object_acl(KIND, oid, Some(a));
            }
            (None, Some(oid)) => {
                self.set_object_acl(KIND, oid, None);
                self.forget_oid(OidClass::ParameterAcl, name);
            }
            (None, None) => {}
        }
    }

    /// Every parameter granted on, as `(oid, name, list)`, by oid.
    #[must_use]
    pub fn parameter_acls(&self) -> Vec<(u32, &str, &[AclItem])> {
        let mut rows: Vec<(u32, &str, &[AclItem])> = self
            .oids
            .iter()
            .filter(|((class, _), _)| *class == OidClass::ParameterAcl)
            .filter_map(|((_, name), oid)| {
                Some((*oid, name.as_str(), self.object_acl_of(KIND, *oid)?))
            })
            .collect();
        rows.sort_by_key(|r| r.0);
        rows
    }
}
