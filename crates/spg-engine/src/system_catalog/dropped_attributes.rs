//! `pg_attribute`'s placeholder for a dropped column.
//!
//! PostgreSQL keeps the row, under the column's number, as
//! `........pg.dropped.N........` with no type (`atttypid` 0) and no
//! constraints, but with its type's storage and its collation still set.

use spg_storage::{DroppedColumn, Row, Value};

use super::{builtin_types, char1, pg_attr_collation_named, pg_atttypmod, pg_type_oid};

pub(super) fn dropped_attribute_row(attrelid: i64, d: &DroppedColumn) -> Row<'static> {
    let (typlen, byval, align, storage) =
        builtin_types::layout(pg_type_oid(d.ty)).unwrap_or((-1, false, "i", "x"));
    Row::new(alloc::vec![
        Value::BigInt(attrelid),
        Value::text(alloc::format!("........pg.dropped.{}........", d.attnum)),
        Value::BigInt(0), // atttypid
        Value::SmallInt(typlen),
        Value::SmallInt(i16::try_from(d.attnum).expect("≤ 32k columns")),
        Value::Int(pg_atttypmod(d.ty)),
        Value::SmallInt(0), // attndims
        Value::Bool(byval),
        char1(align),
        char1(storage),
        char1(""),          // attcompression
        Value::Bool(false), // attnotnull
        Value::Bool(false), // atthasdef
        Value::Bool(false),
        char1(""),          // attidentity
        char1(""),          // attgenerated
        Value::Bool(true),  // attisdropped
        Value::Bool(true),  // attislocal
        Value::SmallInt(0), // attinhcount
        Value::BigInt(pg_attr_collation_named(d.ty, d.collation_name.as_deref())),
        Value::Null, // attstattarget
        Value::Null, // attacl
        Value::Null,
        Value::Null,
        Value::Null,
    ])
}
