//! What MySQL refuses of a trigger's body as it is made: an assignment to
//! OLD, to NEW after the row is written or in a DELETE trigger, a row the
//! event has none of, wherever the body reads it, and, once those pass, a
//! column of NEW or OLD the table has none of.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_sql::mysql_trigger::MysqlTriggerSet;
use spg_storage::ColumnSchema;

use super::refused;
use crate::EngineError;

fn no_row(row: &str, event: &str) -> EngineError {
    refused(alloc::format!(
        "There is no {row} row in on {event} trigger"
    ))
}

/// The columns `e` reads of NEW or OLD, its subqueries included, as (row, column), uppercased row.
pub(super) fn row_refs(e: &Expr) -> Vec<(String, String)> {
    let mut refs = Vec::new();
    crate::dml::view_refs::each_column(&mut e.clone(), &mut |c| {
        let row = c.qualifier.as_ref().map(|q| q.to_ascii_uppercase());
        if let Some(row) = row.filter(|r| matches!(r.as_str(), "NEW" | "OLD")) {
            refs.push((row, c.name.clone()));
        }
    });
    refs
}

pub(super) fn check(
    sets: &[MysqlTriggerSet],
    (after, event): (bool, &str),
    cols: &[ColumnSchema],
) -> Result<(), EngineError> {
    let missing = |(row, event): (&str, &str)| {
        (row == "OLD" && event == "INSERT") || (row == "NEW" && event == "DELETE")
    };
    let mut named = Vec::new();
    for set in sets {
        let row = set.row.to_ascii_uppercase();
        if row == "OLD" {
            return Err(refused(
                "Updating of OLD row is not allowed in trigger".into(),
            ));
        }
        if row != "NEW" {
            let dot = if row.is_empty() { "" } else { "." };
            return Err(refused(alloc::format!(
                "Unknown system variable '{}{dot}{}'",
                set.row,
                set.column
            )));
        }
        if missing((&row, event)) {
            return Err(no_row(&row, event));
        }
        if after {
            return Err(refused(
                "Updating of NEW row is not allowed in after trigger".into(),
            ));
        }
        named.push((row, set.column.clone()));
        for (row, column) in row_refs(&set.value) {
            if missing((&row, event)) {
                return Err(no_row(&row, event));
            }
            named.push((row, column));
        }
    }
    for (row, column) in named {
        if !cols.iter().any(|c| c.name.eq_ignore_ascii_case(&column)) {
            return Err(refused(alloc::format!(
                "Unknown column '{column}' in '{row}'"
            )));
        }
    }
    Ok(())
}
