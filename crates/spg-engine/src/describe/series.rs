//! The type `generate_series` returns, from its bounds.

use spg_sql::ast::Expr;
use spg_storage::{Catalog, ColumnSchema, DataType};

/// timestamptz for a timestamptz or date bound, timestamp for a timestamp,
/// numeric, bigint, and integer for integers; bigint when a bound cannot be
/// typed here.
pub(crate) fn series_type(args: &[Expr], cols: &[ColumnSchema], cat: &Catalog) -> DataType {
    let bounds: Option<alloc::vec::Vec<DataType>> = args
        .iter()
        .take(2)
        .map(|a| super::describe_expr_in(a, cols, Some(cat)).map(|s| s.ty))
        .collect();
    let Some(bounds) = bounds else {
        return DataType::BigInt;
    };
    let any = |f: fn(&DataType) -> bool| bounds.iter().any(f);
    if any(|t| matches!(t, DataType::Timestamptz | DataType::Date)) {
        DataType::Timestamptz
    } else if any(|t| matches!(t, DataType::Timestamp)) {
        DataType::Timestamp
    } else if any(|t| matches!(t, DataType::Numeric { .. })) {
        DataType::Numeric {
            precision: 0,
            scale: 0,
        }
    } else if any(|t| matches!(t, DataType::BigInt)) {
        DataType::BigInt
    } else if bounds
        .iter()
        .all(|t| matches!(t, DataType::Int | DataType::SmallInt | DataType::Text))
    {
        DataType::Int
    } else {
        DataType::BigInt
    }
}
