//! The user types pg_type lists, and their oids.

use super::*;

pub(crate) fn user_type_oids(
    cat: &Catalog,
) -> (
    alloc::vec::Vec<(alloc::string::String, i64)>,
    alloc::vec::Vec<(alloc::string::String, i64)>,
    alloc::vec::Vec<(alloc::string::String, i64)>,
) {
    let enums = cat
        .enum_types()
        .keys()
        .enumerate()
        .map(|(i, n)| (n.clone(), 50_001 + i as i64))
        .collect();
    let composites = cat
        .composite_types()
        .keys()
        .enumerate()
        .map(|(i, n)| (n.clone(), 54_001 + i as i64))
        .collect();
    let domains = cat
        .domain_types()
        .keys()
        .enumerate()
        .map(|(i, n)| (n.clone(), 58_001 + i as i64))
        .collect();
    (enums, composites, domains)
}

/// 8.0.3 — the length of a catalogued type by oid: a built-in's own, an
/// enum's 4, a domain's base type's, and -1 for a composite or anything
/// variable.
pub(super) fn type_len_of_oid(cat: &Catalog, oid: i64) -> i16 {
    let (enums, _, domains) = user_type_oids(cat);
    if enums.iter().any(|(_, o)| *o == oid) {
        return 4;
    }
    if let Some((name, _)) = domains.iter().find(|(_, o)| *o == oid) {
        return cat
            .domain_types()
            .get(name)
            .and_then(pg_type_oid_for_domain_base)
            .map_or(-1, |base| type_len_of_oid(cat, base));
    }
    PG_SCALAR_TYPES
        .iter()
        .find(|t| t.0 == oid)
        .map_or(-1, |t| t.2)
}
