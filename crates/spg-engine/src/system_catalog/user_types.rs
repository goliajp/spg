//! The user types pg_type lists, and their oids.

use super::*;

pub(crate) fn user_type_oids(
    cat: &Catalog,
) -> (
    alloc::vec::Vec<(alloc::string::String, i64)>,
    alloc::vec::Vec<(alloc::string::String, i64)>,
    alloc::vec::Vec<(alloc::string::String, i64)>,
) {
    let with_oid = |keys: alloc::vec::Vec<&alloc::string::String>| {
        keys.into_iter()
            .map(|k| (k.clone(), type_oid(cat, k)))
            .collect::<alloc::vec::Vec<_>>()
    };
    let enums = with_oid(cat.enum_types().keys().collect());
    let composites = with_oid(cat.composite_types().keys().collect());
    let domains = with_oid(cat.domain_types().keys().collect());
    (enums, composites, domains)
}

/// A user type's OID, given when it was created.
pub(crate) fn type_oid(cat: &Catalog, key: &str) -> i64 {
    i64::from(
        cat.oid_of(spg_storage::OidClass::Type, key)
            .expect("every user type is given an OID when created"),
    )
}

/// The element type of a user type's array type, by OID.
pub(crate) fn array_element_oid(cat: &Catalog, oid: i64) -> Option<i64> {
    let key = cat.object_for_oid(spg_storage::OidClass::ArrayType, u32::try_from(oid).ok()?)?;
    cat.oid_of(spg_storage::OidClass::Type, key).map(i64::from)
}

/// The OID of a composite type's `pg_class` row.
pub(crate) fn composite_relation_oid(cat: &Catalog, key: &str) -> i64 {
    i64::from(
        cat.oid_of(spg_storage::OidClass::CompositeRelation, key)
            .expect("every composite type is given a relation OID when created"),
    )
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

/// The pg_depend edges between user types, as PostgreSQL 18.6 records them:
/// a composite's relation on its own type (`i`) and each field on the type
/// it holds (`n`), a domain on the domain it is built on (`n`). `pg_dump`
/// orders its `CREATE TYPE`s by these.
pub(super) fn type_dependencies(
    cat: &Catalog,
) -> alloc::vec::Vec<((i64, i64, i32), (i64, i64, i32), &'static str)> {
    let (enums, composites, domains) = user_type_oids(cat);
    let oid_of = |key: &str| {
        enums
            .iter()
            .chain(&composites)
            .chain(&domains)
            .find(|(n, _)| n == key)
            .map(|(_, o)| *o)
    };
    let mut out = alloc::vec::Vec::new();
    for (key, def) in cat.composite_types() {
        let rel = composite_relation_oid(cat, key);
        if let Some(own) = oid_of(key) {
            out.push(((1259, rel, 0), (1247, own, 0), "i"));
        }
        for (i, user) in def.field_user_types.iter().enumerate() {
            if let Some(field) = user.as_deref().and_then(oid_of) {
                let attnum = i32::try_from(i + 1).unwrap_or(i32::MAX);
                out.push(((1259, rel, attnum), (1247, field, 0), "n"));
            }
        }
    }
    for (key, elem) in enums.iter().chain(&composites).chain(&domains) {
        if let Some(arr) = cat.array_type_oid(key) {
            out.push(((1247, i64::from(arr), 0), (1247, *elem, 0), "i"));
        }
    }
    for (key, def) in cat.domain_types() {
        if let (Some(me), Some(base)) = (oid_of(key), def.base_domain.as_deref().and_then(oid_of)) {
            out.push(((1247, me, 0), (1247, base, 0), "n"));
        }
    }
    out
}
