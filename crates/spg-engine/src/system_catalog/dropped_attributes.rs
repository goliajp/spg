//! `pg_attribute`'s placeholder for a dropped column.
//!
//! PostgreSQL keeps the row, under the column's number, as
//! `........pg.dropped.N........` with no type (`atttypid` 0) and no
//! constraints, but with its type's storage and its collation still set.

use spg_storage::{DroppedColumn, Row, Value};

use super::{char1, pg_attr_collation_named, pg_atttypmod, pg_type_len};

pub(super) fn dropped_attribute_row(attrelid: i64, d: &DroppedColumn) -> Row<'static> {
    let typlen = pg_type_len(d.ty);
    let align = match typlen {
        1 => "c",
        2 => "s",
        4 => "i",
        _ => "d",
    };
    Row::new(alloc::vec![
        Value::BigInt(attrelid),
        Value::text(alloc::format!("........pg.dropped.{}........", d.attnum)),
        Value::BigInt(0), // atttypid
        Value::Null,      // attstattarget
        Value::SmallInt(typlen),
        Value::SmallInt(i16::try_from(d.attnum).expect("≤ 32k columns")),
        Value::SmallInt(0), // attndims
        Value::Int(pg_atttypmod(d.ty)),
        Value::Bool(typlen > 0 && typlen <= 8),
        char1(if typlen > 0 { "p" } else { "x" }),
        char1(align),
        Value::Bool(false), // attnotnull
        Value::Bool(false), // atthasdef
        char1(""),          // attidentity
        char1(""),          // attgenerated
        Value::Bool(true),  // attisdropped
        Value::Bool(true),  // attislocal
        Value::SmallInt(0), // attinhcount
        Value::BigInt(pg_attr_collation_named(d.ty, d.collation_name.as_deref())),
        Value::Null, // attacl
        char1(""),   // attcompression
        Value::Bool(false),
        Value::Null,
        Value::Null,
        Value::Null,
    ])
}
