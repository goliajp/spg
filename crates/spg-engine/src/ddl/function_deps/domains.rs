//! The domains a function's drop reaches: one whose DEFAULT calls it
//! depends on it as a whole type, which goes under CASCADE with every
//! column and routine using it, as on PostgreSQL 18.6; one whose CHECK
//! calls it loses that constraint alone.

use alloc::vec::Vec;

use spg_storage::{OidClass, TypeUse};

use super::Dependent;
use crate::Engine;

impl Engine {
    /// The domains whose DEFAULT calls `fkey`, and the CHECKs of the
    /// others calling it, each with the oid that places it in the walk.
    pub(super) fn domain_parts_calling(&self, fkey: &str) -> Vec<(Option<i64>, Dependent)> {
        let cat = self.active_catalog();
        let oid = |class, key: &str| cat.oid_of(class, key).map(i64::from);
        let mut out = Vec::new();
        // the listing holds this database's domains alone
        for (key, d) in cat.domain_types().iter() {
            let value = [spg_storage::ColumnSchema::new("value", d.base_type, true)];
            let typ = oid(OidClass::Type, key);
            // a domain over another keeps that one's DEFAULT as its own, as PG does
            if (d.default.as_deref()).is_some_and(|x| self.table_text_calls(x, &value, fkey)) {
                let domain = TypeUse::Domain {
                    domain: key.clone(),
                };
                out.push((typ, Dependent::TypeUse(domain)));
                continue;
            }
            for c in &d.checks {
                if self.table_text_calls(&c.expr, &value, fkey) {
                    let at = typ.and_then(|t| {
                        oid(OidClass::Constraint, &alloc::format!("d{t}/{}", c.name))
                    });
                    out.push((at, Dependent::DomainCheck(key.clone(), c.name.clone())));
                }
            }
        }
        out
    }
}
