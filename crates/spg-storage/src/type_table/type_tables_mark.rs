//! A mark of the user-type tables and of the oid map, which numbers
//! every relation's row type, to tell later whether any changed; and one
//! of the schemas, their ACLs and owners, which decide what a search path reaches.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

use crate::{
    AclItem, Catalog, CompositeDef, CowMeta, DomainDef, EnumDef, NonTableKind, RangeTypeDef,
    oid_map::OidMap,
};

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
fn same<K, T>(now: &CowMeta<BTreeMap<K, T>>, then: &CowMeta<BTreeMap<K, T>>) -> bool {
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

/// The schemas, their ACLs and the owners as one catalog held them: a
/// schema dropped and made again under its name, renamed, granted on or
/// given to another owner is no longer the one the mark holds. The owners
/// are those of views and types too, one table. Holding them makes the
/// next write copy them.
#[derive(Clone)]
pub struct SchemaMark {
    schemas: CowMeta<BTreeSet<String>>,
    acls: CowMeta<BTreeMap<String, Vec<AclItem>>>,
    owners: CowMeta<BTreeMap<(NonTableKind, String), String>>,
}

impl core::fmt::Debug for SchemaMark {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("SchemaMark")
    }
}

impl Catalog {
    /// A mark of this catalog's schemas, ACLs and owners as they stand.
    #[must_use]
    pub fn schema_mark(&self) -> SchemaMark {
        SchemaMark {
            schemas: self.schemas.clone(),
            acls: self.schema_acls.clone(),
            owners: self.object_owners.clone(),
        }
    }

    /// Whether this catalog's schemas, ACLs and owners are the ones `mark`
    /// holds. A table never written is still the one a catalog starts with.
    #[must_use]
    pub fn schemas_unchanged(&self, mark: &SchemaMark) -> bool {
        let set = match (&self.schemas, &mark.schemas) {
            (CowMeta::Inline(a), CowMeta::Inline(b)) => a.is_empty() && b.is_empty(),
            (now, then) => now.same_arc(then),
        };
        set && same(&self.schema_acls, &mark.acls) && same(&self.object_owners, &mark.owners)
    }
}
