//! The column type of a set-returning function with one column.

use spg_storage::{ColumnSchema, DataType};

/// The type a set-returning function's single column carries, for the names this build knows.
///
/// v7.40.10 — one place, because Describe and the executor disagreeing
/// about it is the failure being fixed, pointed the other way. Anything
/// unknown is TEXT, which is what the SRFs outside this list return.
pub(super) fn srf_column_type(fname: &str) -> DataType {
    match fname.to_ascii_lowercase().as_str() {
        "generate_series" | "generate_subscripts" => DataType::BigInt,
        other => json_srf_type(other).unwrap_or(DataType::Text),
    }
}

/// The value type of the json set-returning functions that yield json or jsonb (`name` lowercase).
pub(super) fn json_srf_type(name: &str) -> Option<DataType> {
    match name {
        "jsonb_array_elements" | "jsonb_path_query" | "jsonb_path_query_tz" => {
            Some(DataType::Jsonb)
        }
        "json_array_elements" => Some(DataType::Json),
        _ => None,
    }
}

/// The name of the WITH ORDINALITY column: the alias at `at`, else `ordinality`.
pub(super) fn ordinality_name(t: &spg_sql::ast::TableRef, at: usize) -> alloc::string::String {
    let alias = t.unnest_column_aliases.get(at).cloned();
    alias.unwrap_or_else(|| alloc::string::String::from("ordinality"))
}

/// The one column of a lone FROM item whose row type is its function's base type, beside the
/// slots a select-list set-returning call adds (`SELECT f(), x FROM jsonb_array_elements(…) x`).
pub(crate) fn lone_scalar_row(cols: &[ColumnSchema]) -> Option<usize> {
    let mut own = cols
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.name.starts_with("__srf_"));
    match (own.next(), own.next()) {
        (Some((i, c)), None) if c.scalar_row_source => Some(i),
        _ => None,
    }
}

/// The column type of a FROM item the parser rewrote into `unnest(<srf>(…))`, whose element
/// type the array alone cannot tell: json and jsonb elements share one value, and an `oid[]`
/// holds its elements as bigints.
pub(crate) fn unnested_srf_type(arr: &spg_sql::ast::Expr) -> Option<DataType> {
    if super::describe_expr_type(arr, &[]) == Some(DataType::OidArray) {
        return Some(DataType::Oid);
    }
    let spg_sql::ast::Expr::FunctionCall { name, .. } = arr else {
        return None;
    };
    json_srf_type(&name.to_ascii_lowercase())
}

/// A column's type, or, where no column has the name, the type of a FROM item's whole row when
/// the item is a function returning a base type: the row is its one column's value.
pub(super) fn column_or_whole_row(
    cols: &[ColumnSchema],
    c: &spg_sql::ast::ColumnName,
) -> Option<(DataType, bool)> {
    if let Some(found) = super::columns::find(cols, c) {
        return Some(found);
    }
    if c.qualifier.is_some() {
        return None;
    }
    // in a join the item's one column is `<item>.<column>`
    let prefix = alloc::format!("{}.", c.name);
    let mut named = cols.iter().filter(|s| s.name.starts_with(&prefix));
    let col = match (named.next(), named.next()) {
        (Some(s), None) if s.scalar_row_source => s,
        (Some(_), _) => return None,
        (None, _) => &cols[lone_scalar_row(cols)?],
    };
    Some((col.ty, true))
}

pub(crate) fn is_tsvector(
    expr: &spg_sql::ast::Expr,
    cols: &[ColumnSchema],
    cat: Option<&spg_storage::Catalog>,
) -> bool {
    super::describe_expr_in(expr, cols, cat).is_some_and(|shape| shape.ty == DataType::TsVector)
}
