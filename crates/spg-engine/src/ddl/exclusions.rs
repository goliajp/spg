//! An `EXCLUDE` constraint as a table stores it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, ExclusionConstraint};

use crate::EngineError;

/// The constraint `name`/`method`/`elements` over `columns` of the table
/// stored at `table_key`; unnamed, it is `<table>_<columns…>_excl`.
pub(crate) fn stored(
    (name, method, elements): (Option<&String>, Option<&String>, &[(String, String)]),
    (deferrable, initially_deferred): (bool, bool),
    columns: &[ColumnSchema],
    table_key: &str,
) -> Result<ExclusionConstraint, EngineError> {
    let elements = (elements.iter())
        .map(
            |(col, op)| match columns.iter().position(|c| c.name == *col) {
                Some(pos) => Ok((pos, op.clone())),
                None => Err(EngineError::Unsupported(alloc::format!(
                    "column \"{col}\" named in key does not exist"
                ))),
            },
        )
        .collect::<Result<Vec<_>, _>>()?;
    let name = name.cloned().unwrap_or_else(|| {
        let mut joined = String::from(spg_storage::shown_relname(table_key));
        for (pos, _) in &elements {
            joined.push('_');
            joined.push_str(&columns[*pos].name);
        }
        joined + "_excl"
    });
    Ok(ExclusionConstraint {
        name,
        method: method.cloned(),
        elements,
        deferrable,
        initially_deferred,
    })
}
