//! The array type every enum, domain and composite type has (`_mood` for
//! `mood`). It has no definition of its own: it is numbered by its element
//! type's key, and is created, renamed and dropped with that type.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Catalog, OidClass};

impl Catalog {
    /// Number a new user type and its array type, the array first as
    /// PostgreSQL does.
    pub(crate) fn assign_type_oids(&mut self, key: &str) {
        self.assign_oid(OidClass::ArrayType, key);
        self.assign_oid(OidClass::Type, key);
    }

    pub(crate) fn forget_type_oids(&mut self, key: &str) {
        self.forget_oid(OidClass::Type, key);
        self.forget_oid(OidClass::ArrayType, key);
    }

    /// The OID of the array type of the user type keyed `key`.
    #[must_use]
    pub fn array_type_oid(&self, key: &str) -> Option<u32> {
        self.oid_of(OidClass::ArrayType, key)
    }

    /// Number the array types of user types created before array types
    /// were kept, in key order. `true` when any was numbered: the caller
    /// then writes a snapshot so the numbers hold from here on.
    pub fn number_missing_array_types(&mut self) -> bool {
        let missing: Vec<String> = self
            .enum_types()
            .keys()
            .chain(self.domain_types().keys())
            .chain(self.composite_types().keys())
            .filter(|k| self.array_type_oid(k).is_none())
            .cloned()
            .collect();
        for key in &missing {
            self.assign_oid(OidClass::ArrayType, key);
        }
        !missing.is_empty()
    }
}
