//! PostgreSQL type modifiers derived from declared storage types.

use alloc::string::String;

use spg_storage::{ColumnSchema, DataType};

// a numeric typmod packs the signed scale into its low 11 bits
const NUMERIC_SCALE_SIGN: i32 = 1 << 10;
const NUMERIC_SCALE_MASK: i32 = (NUMERIC_SCALE_SIGN << 1) - 1;

/// [`pg_atttypmod`] of a column, with a time type's precision and an interval's fields.
#[must_use]
pub fn column_atttypmod(col: &ColumnSchema) -> i32 {
    // a domain's column has the domain's type, which takes no modifier
    if col.user_domain_type.is_some() {
        return -1;
    }
    if let Some(t) = crate::eval::cast::interval::column_typmod(col) {
        return t.typmod();
    }
    // an interval array's elements carry the same packed fields and precision
    if col.ty == DataType::IntervalArray {
        let t = spg_sql::interval_typmod::IntervalTypmod {
            fields: col.interval_fields,
            precision: col.time_precision,
        };
        return if t.is_some() { t.typmod() } else { -1 };
    }
    if let Some(n) = col.elem_len {
        // a bit length is the typmod itself, a character one is offset by 4
        let offset = if matches!(col.ty, spg_storage::DataType::ElemArray(_)) {
            0
        } else {
            4
        };
        return i32::try_from(n).map_or(-1, |n| n + offset);
    }
    col.time_precision
        .map_or_else(|| pg_atttypmod(col.ty), i32::from)
}

/// A composite field's `atttypmod`: what it declares beyond its type, else what its type holds.
#[must_use]
pub fn field_atttypmod(def: &spg_storage::CompositeDef, i: usize) -> i32 {
    match def.field_typmods.get(i) {
        Some(&t) if t != -1 => t,
        _ => def.fields.get(i).map_or(-1, |(_, ty)| pg_atttypmod(*ty)),
    }
}

#[must_use]
pub fn pg_atttypmod(ty: DataType) -> i32 {
    match ty {
        DataType::Char(0) | DataType::Varchar(0) => -1,
        DataType::Varchar(n) | DataType::Char(n) => {
            i32::try_from(n).map_or(-1, |n| n.saturating_add(4))
        }
        DataType::Bit(n) | DataType::BitVarying(n) if n > 0 => i32::try_from(n).unwrap_or(-1),
        DataType::Numeric { precision: 0, .. } => -1,
        DataType::Vector { dim: 0, .. } => -1,
        DataType::Vector { dim, .. } => i32::try_from(dim).unwrap_or(-1),
        DataType::Numeric { precision, scale } => {
            ((i32::from(precision) << 16) | (i32::from(scale) & NUMERIC_SCALE_MASK)) + 4
        }
        _ => -1,
    }
}

pub(crate) fn format_numeric_typmod(typmod: i64) -> String {
    let packed = typmod - 4;
    let precision = (packed >> 16) & 0xFFFF;
    let sign = i64::from(NUMERIC_SCALE_SIGN);
    let scale = ((packed & i64::from(NUMERIC_SCALE_MASK)) ^ sign) - sign;
    alloc::format!("numeric({precision},{scale})")
}
