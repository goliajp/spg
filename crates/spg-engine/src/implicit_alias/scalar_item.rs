//! A function in FROM that returns one column is read by its alias alone too:
//! `SELECT r FROM pg_partition_ancestors('t') r` reads the column, not a row
//! of it, as on PostgreSQL 18.6.

use alloc::string::String;

use spg_sql::ast::{ColumnName, TableRef};

use super::{Scope, Scopes};

/// Mark the item `alias` names as a one-column function's, with its column;
/// the item too, so its name alone reads the column at any level.
pub(super) fn note(scope: &mut Scope, alias: &str, t: &mut TableRef) {
    let Some(call) = &t.table_fn_call else {
        return;
    };
    if t.with_ordinality || t.unnest_column_aliases.len() > 1 {
        return;
    }
    let Some(columns) = crate::table_fn_shape::columns(&call.0) else {
        return;
    };
    let [only] = columns.as_slice() else {
        return;
    };
    // a column alias renames the one column
    let column = t.unnest_column_aliases.first().unwrap_or(&only.name);
    if column == alias {
        return;
    }
    let column = column.clone();
    t.scalar_fn_item = true;
    if let Some(e) = scope.iter_mut().find(|e| e.name == alias) {
        e.scalar_column = Some(column);
    }
}

/// A bare `alias` naming such an item, where it is the level's only item and
/// so no column of another can bear the name, read as the item's column.
pub(super) fn read(c: &mut ColumnName, scopes: &Scopes<'_>) {
    let Some(level) = scopes
        .levels
        .iter()
        .rev()
        .find(|s| s.iter().any(|e| e.name == c.name))
    else {
        return;
    };
    if let [only] = level.as_slice()
        && let Some(column) = &only.scalar_column
    {
        c.qualifier = Some(only.name.clone());
        c.name = String::from(column.as_str());
    }
}
