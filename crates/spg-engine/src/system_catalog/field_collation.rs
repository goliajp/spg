//! `pg_attribute.attcollation` for a composite type's field.

use spg_storage::Catalog;

/// A composite field's `attcollation`: the one it declares, else its type's.
pub(super) fn of(cat: &Catalog, def: &spg_storage::CompositeDef, i: usize, type_oid: i64) -> i64 {
    match def.field_collations.get(i).and_then(Option::as_deref) {
        Some(name) => cat
            .oid_of(spg_storage::OidClass::Collation, name)
            .map_or_else(
                || super::pg_attr_collation_named(def.fields[i].1, Some(name)),
                i64::from,
            ),
        None => super::type_collation_of_oid(cat, type_oid),
    }
}
