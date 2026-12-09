//! What `information_schema` reports of a column's type: its numeric
//! precision and scale, and its declared length.

use spg_storage::{DataType, Value};

/// `numeric_precision` and `numeric_scale` of a column of type `ty`.
pub(super) fn numeric_precision(ty: DataType) -> (Value<'static>, Value<'static>) {
    match ty {
        DataType::SmallInt => (Value::Int(16), Value::Int(0)),
        DataType::Int => (Value::Int(32), Value::Int(0)),
        DataType::BigInt => (Value::Int(64), Value::Int(0)),
        DataType::Float => (Value::Int(53), Value::Null),
        // real carries 24 bits of mantissa
        DataType::Real => (Value::Int(24), Value::Null),
        // an unconstrained numeric has no precision to report
        DataType::Numeric { precision: 0, .. } => (Value::Null, Value::Null),
        DataType::Numeric { precision, scale } => (
            Value::Int(i32::from(precision)),
            // a negative declared scale reads as 2048 + scale, the masked
            // typmod field (PG: -2 -> 2046)
            Value::Int(if scale < 0 {
                2048 + i32::from(scale)
            } else {
                i32::from(scale)
            }),
        ),
        _ => (Value::Null, Value::Null),
    }
}

/// A character type's declared length, and a bit string's in bits, which
/// has no octet length.
pub(super) fn lengths(ty: DataType, user_type: bool) -> (Option<u32>, Option<i32>) {
    match ty {
        DataType::Varchar(n) | DataType::Char(n) if n > 0 && !user_type => (Some(n), None),
        DataType::Bit(n) | DataType::BitVarying(n) if n > 0 => (None, i32::try_from(n).ok()),
        _ => (None, None),
    }
}
