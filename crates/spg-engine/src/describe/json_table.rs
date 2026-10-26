//! A JSON_TABLE column as Describe reports it.

use spg_storage::{ColumnSchema, DataType};

/// One JSON_TABLE column's schema entry, or `None` where the column
/// contributes no single column of its own.
///
/// v7.40.10 — `NESTED` flattens into the parent's list, which is how
/// the executor emits it and how PG describes it.
pub(super) fn column_schema(c: &spg_sql::ast::JsonTableColumn) -> Option<ColumnSchema> {
    use spg_sql::ast::JsonTableColumn as J;
    match c {
        J::Ordinality { name } => Some(ColumnSchema::new(name.clone(), DataType::BigInt, false)),
        J::Regular {
            name, ty, exists, ..
        } => Some(ColumnSchema::new(
            name.clone(),
            if *exists {
                DataType::Bool
            } else {
                crate::conversions::column_type_to_data_type(*ty)
            },
            true,
        )),
        // Handled by the caller, which flattens the child list.
        J::Nested { .. } => None,
    }
}
