//! The `pg_type` rows of user types' array types (`_mood` for `mood`).

use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, Row, Value};

/// PG's `_text`, whose I/O functions every array type shares.
const TEXT_ARRAY_OID: i64 = 1009;

/// A row per user type with an array type, made from the `_text` row and
/// the element's own row: an array lives in its element's schema, belongs
/// to its owner, collates as it does, and aligns to a double only when the
/// element does.
pub(super) fn push_rows(cat: &Catalog, schema: &[ColumnSchema], rows: &mut Vec<Row<'static>>) {
    let col = |name: &str| {
        schema
            .iter()
            .position(|c| c.name == name)
            .expect("pg_type declares the column")
    };
    let (oid, typname, typnamespace, typowner) = (
        col("oid"),
        col("typname"),
        col("typnamespace"),
        col("typowner"),
    );
    let (typelem, typarray, typalign, typcollation) = (
        col("typelem"),
        col("typarray"),
        col("typalign"),
        col("typcollation"),
    );
    let Some(template) = rows
        .iter()
        .find(|r| r.values[oid] == Value::BigInt(TEXT_ARRAY_OID))
        .cloned()
    else {
        return;
    };
    let arrays: Vec<Row<'static>> = rows
        .iter()
        .filter_map(|elem| {
            let Value::BigInt(arr) = elem.values[typarray] else {
                return None;
            };
            let Value::BigInt(elem_oid) = elem.values[oid] else {
                return None;
            };
            // information_schema's array types are built in, as their elements are
            let built_in = elem.values[typnamespace]
                == Value::BigInt(spg_sql::catalog_registry::INFORMATION_SCHEMA_OID);
            if !built_in {
                cat.object_for_oid(spg_storage::OidClass::ArrayType, u32::try_from(arr).ok()?)?;
            }
            let mut r = template.clone();
            r.values[oid] = Value::BigInt(arr);
            let Value::Text(name) = &elem.values[typname] else {
                return None;
            };
            r.values[typname] = Value::text(alloc::format!("_{name}"));
            r.values[typnamespace] = elem.values[typnamespace].clone();
            r.values[typowner] = elem.values[typowner].clone();
            r.values[typelem] = Value::BigInt(elem_oid);
            let double = elem.values[typalign] == Value::Char1(b'd');
            r.values[typalign] = Value::Char1(if double { b'd' } else { b'i' });
            r.values[typcollation] = elem.values[typcollation].clone();
            Some(r)
        })
        .collect();
    rows.extend(arrays);
}
