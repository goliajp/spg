//! The primary key a CREATE TABLE declares, before the table exists.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::TableConstraint;
use spg_storage::ColumnSchema;

/// The positions of the columns of the primary key declared inline
/// (`inline`) or as a table constraint; `None` when there is none.
pub(super) fn primary_key(
    cols: &[ColumnSchema],
    inline: &[String],
    constraints: &[TableConstraint],
) -> Option<Vec<usize>> {
    let names: Vec<&String> = if inline.is_empty() {
        constraints.iter().find_map(|c| match c {
            TableConstraint::PrimaryKey { columns, .. } => Some(columns.iter().collect()),
            _ => None,
        })?
    } else {
        inline.iter().collect()
    };
    Some(
        names
            .iter()
            .filter_map(|n| cols.iter().position(|c| c.name == **n))
            .collect(),
    )
}
