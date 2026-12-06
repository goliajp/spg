//! The numbered objects of a catalog, to tell what a command made and dropped.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, OidClass};

use super::context::Address;

/// The catalog a registry class is listed in; `None` for what no event
/// trigger is told of.
pub(super) const fn catalog_of(class: OidClass) -> Option<i64> {
    Some(match class {
        OidClass::Type | OidClass::ArrayType | OidClass::RowType => 1247,
        OidClass::CompositeRelation
        | OidClass::Table
        | OidClass::View
        | OidClass::Sequence
        | OidClass::SerialSequence
        | OidClass::Index
        | OidClass::ConstraintIndex
        | OidClass::IndexDecl => 1259,
        OidClass::Function => 1255,
        OidClass::Schema => 2615,
        OidClass::Extension => 3079,
        OidClass::Conversion => 2607,
        OidClass::Collation => 3456,
        OidClass::TsConfig => 3602,
        OidClass::TsDict => 3600,
        OidClass::DefaultAcl => 826,
        OidClass::StatisticsExt => 3381,
        OidClass::Cast => 2605,
        OidClass::Operator => 2617,
        OidClass::Publication => 6104,
        OidClass::PublicationRel => 6106,
        OidClass::PublicationNamespace => 6237,
        OidClass::Trigger => 2620,
        OidClass::Constraint => 2606,
        OidClass::EnumLabel
        | OidClass::Database
        | OidClass::EventTrigger
        | OidClass::ParameterAcl => return None,
    })
}

pub(super) const CLASSES: [OidClass; 27] = [
    OidClass::Type,
    OidClass::ArrayType,
    OidClass::RowType,
    OidClass::CompositeRelation,
    OidClass::Table,
    OidClass::View,
    OidClass::Sequence,
    OidClass::SerialSequence,
    OidClass::Index,
    OidClass::ConstraintIndex,
    OidClass::IndexDecl,
    OidClass::Function,
    OidClass::Schema,
    OidClass::Extension,
    OidClass::Conversion,
    OidClass::Collation,
    OidClass::TsConfig,
    OidClass::TsDict,
    OidClass::DefaultAcl,
    OidClass::StatisticsExt,
    OidClass::Cast,
    OidClass::Operator,
    OidClass::Publication,
    OidClass::PublicationRel,
    OidClass::PublicationNamespace,
    OidClass::Trigger,
    OidClass::Constraint,
];

/// The numbered objects, by the catalog they are listed in and their oid.
pub(super) type Registered = BTreeMap<(i64, i64), (OidClass, String)>;

/// The numbered objects of `classes`; listing every class costs as much as
/// the catalog is large.
pub(super) fn registered(cat: &Catalog, classes: &[OidClass]) -> Registered {
    let mut out = Registered::new();
    for &class in classes {
        let Some(catalog) = catalog_of(class) else {
            continue;
        };
        for key in cat.oid_keys(class) {
            #[cfg(test)]
            if class == OidClass::Table {
                super::tests::record_table_visit();
            }
            if let Some(oid) = cat.oid_of(class, &key) {
                out.insert((catalog, i64::from(oid)), (class, key));
            }
        }
    }
    out
}

/// The objects in `after` and not in `before`, in the order they were made.
pub(super) fn made(before: &Registered, after: &Registered, classes: &[OidClass]) -> Vec<Address> {
    after
        .iter()
        .filter(|(at, (class, _))| classes.contains(class) && !before.contains_key(at))
        .map(|((class, oid), _)| (*class, *oid, 0))
        .collect()
}
