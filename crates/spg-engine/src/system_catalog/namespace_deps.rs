//! The pg_depend edges PostgreSQL 18.6 records from an object to the schema
//! it is in (`n`): every relation but an index and a composite type's own
//! (`relkind` r, p, v, m, S), every enum, domain and composite type, every
//! function; and a user rule's edge to its table (`a`). `pg_dump` orders a
//! schema's objects after the schema by them.

use super::*;

type Edge = ((i64, i64, i32), (i64, i64, i32), &'static str);

/// The schema oid a key's object is in.
fn schema_of_key(cat: &Catalog, key: &str) -> i64 {
    match spg_sql::namespace::schema_of(key) {
        "" => schema_oid(cat, "public"),
        s => schema_oid(cat, s),
    }
}

pub(super) fn namespace_dependencies(cat: &Catalog) -> Vec<Edge> {
    let mut out = Vec::new();
    let mut relation = |key: &str| {
        if let Some(oid) = relation_oid(cat, key) {
            out.push(((1259, oid, 0), (2615, schema_of_key(cat, key), 0), "n"));
        }
    };
    for key in cat.visible_relation_keys() {
        relation(&key);
    }
    for key in cat
        .views_all()
        .keys()
        .filter(|k| cat.in_current_database(k))
    {
        relation(key);
    }
    for (key, _) in relation_oids::sequences_here(cat) {
        relation(&key);
    }
    let (enums, composites, domains) = user_types::user_type_oids(cat);
    for (key, oid) in enums.iter().chain(&composites).chain(&domains) {
        out.push(((1247, *oid, 0), (2615, schema_of_key(cat, key), 0), "n"));
    }
    for key in cat.functions().keys() {
        let oid = function_oids::function_oid_of_key(cat, key);
        out.push(((1255, oid, 0), (2615, schema_of_key(cat, key), 0), "n"));
    }
    // a user rule goes with its table
    for (i, r) in cat
        .rules()
        .iter()
        .enumerate()
        .filter(|(_, r)| cat.in_current_database(&r.table))
    {
        if let Some(table) = relation_oid(cat, &r.table) {
            #[allow(clippy::cast_possible_wrap)] // rules number far below i64::MAX
            out.push(((2618, RULE_OID_BASE + i as i64, 0), (1259, table, 0), "a"));
        }
    }
    out
}
