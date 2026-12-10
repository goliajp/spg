//! A mark of the user-type tables and of the oid map, which numbers
//! every relation's row type, to tell later whether any changed.

use alloc::collections::BTreeMap;
use alloc::string::String;

use crate::{Catalog, CompositeDef, CowMeta, DomainDef, EnumDef, RangeTypeDef, oid_map::OidMap};

/// The enum, domain, composite and range tables, and the oid map that
/// numbers each relation's row type, as one catalog held them.
/// Holding the tables makes the next write to any of them copy it rather
/// than change it in place, so a table still shared with the mark is the
/// same table.
#[derive(Clone)]
pub struct TypeTablesMark {
    enums: CowMeta<BTreeMap<String, EnumDef>>,
    domains: CowMeta<BTreeMap<String, DomainDef>>,
    composites: CowMeta<BTreeMap<String, CompositeDef>>,
    ranges: CowMeta<BTreeMap<String, RangeTypeDef>>,
    oids: CowMeta<OidMap>,
}

impl core::fmt::Debug for TypeTablesMark {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("TypeTablesMark")
    }
}

/// Whether `now` is the table `then` marked: the same shared table, or
/// both still the empty table a catalog starts with.
fn same<T>(now: &CowMeta<BTreeMap<String, T>>, then: &CowMeta<BTreeMap<String, T>>) -> bool {
    match (now, then) {
        (CowMeta::Inline(a), CowMeta::Inline(b)) => a.is_empty() && b.is_empty(),
        _ => now.same_arc(then),
    }
}

impl Catalog {
    /// A mark of this catalog's user-type tables as they stand.
    #[must_use]
    pub fn type_tables_mark(&self) -> TypeTablesMark {
        TypeTablesMark {
            enums: self.enum_types.clone(),
            domains: self.domain_types.clone(),
            composites: self.composite_types.clone(),
            ranges: self.range_types.clone(),
            oids: self.oids.clone(),
        }
    }

    /// Whether this catalog's user-type tables are the ones `mark` holds.
    #[must_use]
    pub fn type_tables_unchanged(&self, mark: &TypeTablesMark) -> bool {
        same(&self.enum_types, &mark.enums)
            && same(&self.domain_types, &mark.domains)
            && same(&self.composite_types, &mark.composites)
            && same(&self.range_types, &mark.ranges)
            && match (&self.oids, &mark.oids) {
                (CowMeta::Inline(a), CowMeta::Inline(b)) => a == b,
                (now, then) => now.same_arc(then),
            }
    }
}
