//! Catalog entries for the indexes supporting exclusion constraints.

use super::{Catalog, CatalogIndex, OidClass, Vec, index_key};

pub(in crate::system_catalog) fn exclusion_index_oid(
    cat: &Catalog,
    table: &str,
    name: &str,
) -> i64 {
    let key = index_key(cat, table, name);
    i64::from(
        cat.oid_of(OidClass::ConstraintIndex, &key)
            .expect("a backing index receives an OID when its exclusion constraint is created"),
    )
}

pub(super) fn index_row(
    table: &str,
    ex: &spg_storage::ExclusionConstraint,
    oid: i64,
) -> CatalogIndex {
    let columns: Vec<usize> = ex.elements.iter().map(|(position, _)| *position).collect();
    let n_key = columns.len();
    CatalogIndex {
        oid,
        table: table.into(),
        key_name: ex.name.clone(),
        name: ex.name.clone(),
        columns,
        included: Vec::new(),
        is_unique: false,
        is_primary: false,
        is_exclusion: true,
        is_immediate: !ex.deferrable,
        am_oid: match ex.method.as_deref() {
            Some("gist") => 783,
            Some("spgist") => 4000,
            Some("hash") => 405,
            _ => 403,
        },
        partial_predicate: None,
        expression: None,
        nulls_not_distinct: false,
        is_storage: false,
        only: false,
        backs_constraint: None,
        part_expressions: alloc::vec![None; n_key],
        part_orders: alloc::vec![spg_storage::KeyOrder::default(); n_key],
        part_opclasses: alloc::vec![None; n_key],
        part_collations: alloc::vec![None; n_key],
    }
}
