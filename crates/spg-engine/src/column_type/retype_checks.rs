//! Constraints on rewriting a column's type.

use spg_storage::Table;

use crate::{EngineError, system_catalog::referenced_columns};

pub(super) fn column_position(
    table: &Table,
    tbl: &str,
    column: &str,
) -> Result<usize, EngineError> {
    let position = table
        .schema()
        .columns
        .iter()
        .position(|c| c.name.eq_ignore_ascii_case(column))
        .ok_or_else(|| {
            EngineError::Unsupported(alloc::format!(
                "column \"{column}\" of relation \"{tbl}\" does not exist"
            ))
        })?;
    if table.has_cold_rows_fast() && table.count_cold_locators() > 0 {
        return Err(EngineError::Unsupported(alloc::format!(
            "ALTER COLUMN TYPE on {tbl:?}: cold-tier rows exist for this table; \
             cold-tier schema rewrite is a v7.37 candidate. Run COMPACT to bring \
             the cold rows back to the hot tier and retry."
        )));
    }
    Ok(position)
}

pub(super) fn check_generated_dependency(table: &Table, column: &str) -> Result<(), EngineError> {
    let dependent = table.schema().columns.iter().find(|c| {
        c.generated_stored_expr.as_deref().is_some_and(|expr| {
            referenced_columns(table, expr)
                .iter()
                .any(|name| name == column)
        })
    });
    if let Some(dependent) = dependent {
        return Err(EngineError::Raised {
            sqlstate: "0A000".into(),
            message: alloc::format!(
                "cannot alter type of a column used by a generated column\n\
                 DETAIL:  Column \"{column}\" is used by generated column \"{}\".",
                dependent.name
            ),
        });
    }
    Ok(())
}
