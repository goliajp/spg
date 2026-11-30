//! A result column's MySQL type, character set, flags and length.

use spg_storage::{ColumnSchema, DataType, ResultKind};

/// The type a column is sent as: MySQL's BIGINT for an integer or truth
/// value an expression computes (`1`, `coalesce(i, 0)`, `i > 0`), the
/// column's own for one read from a column.
pub(super) fn wire_type(c: &ColumnSchema) -> DataType {
    match c.ty {
        DataType::Bool | DataType::SmallInt | DataType::Int if c.result_kind.widens() => {
            DataType::BigInt
        }
        ty => ty,
    }
}

/// A column's MySQL type, which a timestamp column's declaration decides:
/// DATETIME (`now()` too), or TIMESTAMP for one declared so; and TIME, and
/// BINARY(n) / VARBINARY(n) MySQL's STRING / VAR_STRING of bytes.
pub(super) fn mysql_column_type(c: &ColumnSchema) -> u8 {
    if c.result_kind == ResultKind::NullLiteral {
        return 0x06;
    }
    if let Some(b) = c.mysql_binary {
        return if b.fixed { 0xfe } else { 0xfd };
    }
    match wire_type(c) {
        DataType::Timestamp | DataType::Timestamptz if !c.mysql_declared_timestamp => 0x0c,
        DataType::Time => 0x0b,
        // CHAR is MySQL's STRING, VARCHAR its VAR_STRING
        DataType::Char(_) => 0xfe,
        ty => mysql_field_type(ty),
    }
}

/// A column's length, a temporal one's by its fractional seconds:
/// `DATETIME` 19, `DATETIME(3)` 23, `TIME` 10.
pub(super) fn mysql_column_length(c: &ColumnSchema) -> u32 {
    let fraction = c
        .mysql_fsp
        .filter(|f| *f > 0)
        .map_or(0, |f| u32::from(f) + 1);
    if c.result_kind == ResultKind::NullLiteral {
        return 0;
    }
    if let Some(b) = c.mysql_binary {
        return b.len;
    }
    match c.ty {
        DataType::Timestamp | DataType::Timestamptz => 19 + fraction,
        DataType::Time => 10 + fraction,
        _ => column_length_for(wire_type(c)),
    }
}

pub(super) fn mysql_field_type(ty: DataType) -> u8 {
    match ty {
        DataType::Bool => 0x01,     // MYSQL_TYPE_TINY
        DataType::SmallInt => 0x02, // MYSQL_TYPE_SHORT
        DataType::Int => 0x03,      // MYSQL_TYPE_LONG
        DataType::BigInt => 0x08,   // MYSQL_TYPE_LONGLONG
        DataType::Float => 0x05,    // MYSQL_TYPE_DOUBLE
        // v7.39.2 — a 4-byte float. `Real` was absent from this map and
        // fell to the VAR_STRING catch-all below, while
        // `encode_binary_value` wrote four raw little-endian bytes for
        // it: a prepared-statement client was told "string" and handed
        // a float's bytes, and read them as text. Nothing declared a
        // Real column on the MySQL wire until FLOAT stopped widening to
        // 8 bytes, which is what brought it into view.
        DataType::Real => 0x04,      // MYSQL_TYPE_FLOAT
        DataType::Date => 0x0a,      // MYSQL_TYPE_DATE
        DataType::Timestamp => 0x07, // MYSQL_TYPE_TIMESTAMP
        DataType::Timestamptz => 0x07,
        DataType::Json | DataType::Jsonb => 0xf5, // MYSQL_TYPE_JSON
        DataType::Numeric { .. } => 0xf6,         // MYSQL_TYPE_NEWDECIMAL
        DataType::Bytes => 0xfc,                  // MYSQL_TYPE_BLOB
        // Everything else (Text, Char, Varchar, Uuid, vectors,
        // arrays, ts*, range, hstore, money, time*) decodes as a
        // varchar-string on the wire — clients see the engine's
        // canonical text rendering.
        _ => 0xfd, // MYSQL_TYPE_VAR_STRING
    }
}
/// A date or time column, which MySQL flags BINARY.
pub(super) fn temporal_column(ty: DataType) -> bool {
    matches!(
        ty,
        DataType::Date
            | DataType::Time
            | DataType::Timestamp
            | DataType::Timestamptz
            | DataType::Year
    )
}
/// A column MySQL sends in the `binary` character set.
pub(super) fn binary_column(ty: DataType) -> bool {
    temporal_column(ty)
        || matches!(
            ty,
            DataType::Bool
                | DataType::SmallInt
                | DataType::Int
                | DataType::BigInt
                | DataType::Real
                | DataType::Float
                | DataType::Numeric { .. }
                | DataType::Bytes
        )
}
pub(super) fn column_length_for(ty: DataType) -> u32 {
    match ty {
        // characters, four bytes each in utf8mb4
        DataType::Varchar(n) | DataType::Char(n) => n.saturating_mul(4),
        DataType::Bool => 1,
        DataType::SmallInt => 6,
        DataType::Int => 11,
        DataType::BigInt => 20,
        DataType::Float => 22,
        DataType::Real => 12,
        DataType::Date => 10,
        DataType::Timestamp | DataType::Timestamptz => 26,
        DataType::Numeric { precision, .. } => u32::from(precision) + 2,
        // Large pad for text-shaped — most clients only use this
        // as an upper bound for column display width.
        _ => 16_777_215,
    }
}
