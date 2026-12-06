//! The type `generate_series` returns, from its arguments.

use crate::select::{SrfKind, top_level_srf_kind};
use spg_sql::ast::Expr;
use spg_storage::{Catalog, ColumnSchema, DataType};

/// timestamptz for a timestamptz or date bound, timestamp for a timestamp,
/// numeric, bigint, and integer for integers; bigint when an argument cannot be
/// typed here.
pub(crate) fn series_type(args: &[Expr], cols: &[ColumnSchema], cat: Option<&Catalog>) -> DataType {
    let types: Option<alloc::vec::Vec<DataType>> = args
        .iter()
        .take(2)
        .map(|a| super::describe_expr_in(a, cols, cat).map(|s| s.ty))
        .collect();
    let Some(types) = types else {
        return DataType::BigInt;
    };
    let any = |f: fn(&DataType) -> bool| types.iter().any(f);
    let step = args
        .get(2)
        .and_then(|e| super::describe_expr_in(e, cols, cat))
        .map(|shape| shape.ty);
    if any(|t| matches!(t, DataType::Timestamptz | DataType::Date)) {
        DataType::Timestamptz
    } else if any(|t| matches!(t, DataType::Timestamp)) {
        DataType::Timestamp
    } else if any(|t| matches!(t, DataType::Numeric { .. }))
        || matches!(step, Some(DataType::Numeric { .. }))
    {
        DataType::Numeric {
            precision: 0,
            scale: 0,
        }
    } else if any(|t| matches!(t, DataType::BigInt)) || step == Some(DataType::BigInt) {
        DataType::BigInt
    } else if types
        .iter()
        .all(|t| matches!(t, DataType::Int | DataType::SmallInt | DataType::Text))
    {
        DataType::Int
    } else {
        DataType::BigInt
    }
}

/// The type of the values a set-returning call yields, where its arguments
/// decide it: a series takes its arguments' type, unnest its array's element type.
pub(crate) fn srf_call_type(
    e: &Expr,
    cols: &[ColumnSchema],
    cat: Option<&Catalog>,
) -> Option<DataType> {
    let Expr::FunctionCall { name, args, .. } = e else {
        return None;
    };
    match top_level_srf_kind(e)? {
        SrfKind::GenerateSeries => Some(series_type(args, cols, cat)),
        SrfKind::Unnest => {
            let ty = super::describe_expr_in(&args[0], cols, cat)?.ty;
            if ty == DataType::TsVector {
                Some(DataType::Jsonb)
            } else {
                super::array_element_type(ty)
            }
        }
        SrfKind::GenerateSubscripts => Some(DataType::Int),
        SrfKind::ArrayElements { as_text: true }
        | SrfKind::ObjectKeys
        | SrfKind::RegexpSplitToTable
        | SrfKind::StringToTable => Some(DataType::Text),
        SrfKind::ArrayElements { as_text: false } | SrfKind::PathQuery => {
            super::srf_types::json_srf_type(&name.to_ascii_lowercase())
        }
        SrfKind::RegexpMatches => Some(DataType::TextArray),
        SrfKind::Each { .. } | SrfKind::TsDebug => None,
    }
}

pub(super) fn parameter_oid(
    call: &Expr,
    index: usize,
    cols: &[ColumnSchema],
    cat: &Catalog,
) -> Option<u32> {
    let Expr::FunctionCall { name, args, syntax } = call else {
        return None;
    };
    let kind = top_level_srf_kind(call)?;
    if *syntax == spg_sql::ast::CallSyntax::Written
        && crate::default_text::user_call_args::reached_over(cat, name, args, cols).is_some()
    {
        return None;
    }
    match kind {
        SrfKind::RegexpSplitToTable | SrfKind::StringToTable => Some(25),
        SrfKind::ArrayElements { .. } => {
            if name
                .get(..5)
                .is_some_and(|s| s.eq_ignore_ascii_case("jsonb"))
            {
                Some(3802)
            } else {
                Some(114)
            }
        }
        SrfKind::GenerateSeries
            if args.iter().take(2).any(|arg| {
                super::describe_expr_in(arg, cols, Some(cat)).is_some_and(|shape| {
                    matches!(
                        shape.ty,
                        DataType::Int
                            | DataType::BigInt
                            | DataType::SmallInt
                            | DataType::Numeric { .. }
                            | DataType::Date
                            | DataType::Timestamp
                            | DataType::Timestamptz
                    )
                })
            }) =>
        {
            let ty = series_type(args, cols, Some(cat));
            match (ty, index) {
                (DataType::Timestamp | DataType::Timestamptz, 2) => Some(1186),
                (_, 3) => Some(25),
                (ty, _) => u32::try_from(crate::system_catalog::pg_type_oid(ty)).ok(),
            }
        }
        _ => None,
    }
}
