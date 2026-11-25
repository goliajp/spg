//! The types `information_schema` holds, in `pg_type` with PostgreSQL
//! 18.6's oids: its five domains, and a row type for each of its views,
//! whose oid is two past the view's (the array type takes the one between).
//! Their I/O functions and the domains' layout come from what they are made
//! of; the array types are made beside the other array types.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::catalog_registry::{INFORMATION_SCHEMA_OID, INFORMATION_SCHEMA_RELATIONS};
use spg_storage::{Catalog, ColumnSchema, DataType, Row, Value};

/// The row type of the `information_schema` view whose oid is `relid`.
pub(crate) fn row_type_of(relid: i64) -> Option<i64> {
    (INFORMATION_SCHEMA_RELATIONS.iter())
        .any(|(_, oid, _)| *oid == relid)
        .then_some(relid + 2)
}

/// `build(oid, typname, typlen, typtype, typcategory)` makes a row's
/// common part, in `pg_catalog`; this moves each into `information_schema`.
pub(super) fn push_rows(
    cat: &Catalog,
    schema: &[ColumnSchema],
    rows: &mut Vec<Row<'static>>,
    build: &dyn Fn(i64, &str, i16, &str, &str, i64) -> Row<'static>,
) {
    let col = |name: &str| {
        (schema.iter())
            .position(|c| c.name == name)
            .expect("pg_type declares the column")
    };
    let namespace = col("typnamespace");
    let mut push = |mut r: Row<'static>| {
        r.values[namespace] = Value::BigInt(INFORMATION_SCHEMA_OID);
        rows.push(r);
    };
    for d in &crate::info_schema_domains::information_schemas_own() {
        let (_, bare) = spg_sql::namespace::split_key(&d.name);
        let full = alloc::format!("information_schema.{bare}");
        let Some((.., oid)) = (super::INFORMATION_SCHEMA_DOMAINS.iter()).find(|(n, ..)| *n == full)
        else {
            continue;
        };
        let base = match d.base_type {
            DataType::Name => 19,
            DataType::Int => 23,
            DataType::Timestamptz => 1184,
            _ => 1043,
        };
        let mut r = build(*oid, bare, -1, "d", "N", oid - 1);
        r.values[col("typbasetype")] = Value::BigInt(base);
        r.values[col("typtypmod")] = Value::Int(crate::ddl::domain_type::typmod(d));
        let collation = crate::ddl::domain_type::oid(cat, d).unwrap_or(0);
        r.values[col("typcollation")] = Value::BigInt(collation);
        if let Some(default) = &d.default {
            r.values[col("typdefault")] = Value::text(String::from(default.as_str()));
        }
        push(r);
    }
    for (name, relid, _) in INFORMATION_SCHEMA_RELATIONS {
        let mut r = build(relid + 2, name, -1, "c", "C", relid + 1);
        r.values[col("typrelid")] = Value::BigInt(*relid);
        push(r);
    }
}
