//! The type `generate_series` returns, from its bounds.

use spg_sql::ast::Expr;
use spg_storage::{Catalog, ColumnSchema, DataType};

/// timestamptz for a timestamptz or date bound, timestamp for a timestamp,
/// numeric, bigint, and integer for integers; bigint when a bound cannot be
/// typed here.
pub(crate) fn series_type(args: &[Expr], cols: &[ColumnSchema], cat: Option<&Catalog>) -> DataType {
    let bounds: Option<alloc::vec::Vec<DataType>> = args
        .iter()
        .take(2)
        .map(|a| super::describe_expr_in(a, cols, cat).map(|s| s.ty))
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

/// The type of the values a set-returning call yields, where its arguments
/// decide it: a series takes its bounds' type, unnest its array's element type.
pub(crate) fn srf_call_type(
    e: &Expr,
    cols: &[ColumnSchema],
    cat: Option<&Catalog>,
) -> Option<DataType> {
    let Expr::FunctionCall { name, args, .. } = e else {
        return None;
    };
    match (name.to_ascii_lowercase().as_str(), args.as_slice()) {
        ("generate_series", _) => Some(series_type(args, cols, cat)),
        ("unnest", [a]) => {
            let ty = super::describe_expr_in(a, cols, cat)?.ty;
            if ty == DataType::TsVector {
                Some(DataType::Jsonb)
            } else {
                super::array_element_type(ty)
            }
        }
        _ => super::srf_types::unnested_srf_type(e),
    }
}
