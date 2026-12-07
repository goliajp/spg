//! Bind written statistics columns against the target relation.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::SrcToken;
use spg_sql::namespace::split_key;
use spg_storage::TableSchema;

use crate::EngineError;

pub(super) fn bind_parenthesized_column(
    schema: &TableSchema,
    database: &str,
    qualifier: &[String],
    column: &str,
    token: SrcToken,
) -> Result<(), EngineError> {
    let (table_schema, table_name) = split_key(&schema.name);
    let at = |sqlstate: &'static str, message: String| EngineError::At {
        inner: Box::new(EngineError::Raised {
            sqlstate: sqlstate.into(),
            message,
        }),
        token,
    };
    let column_ref = || {
        qualifier
            .iter()
            .map(String::as_str)
            .chain([column])
            .collect::<Vec<_>>()
            .join(".")
    };
    let table = match qualifier {
        [] => None,
        [table] => Some((table_schema, table.as_str())),
        [schema, table] => Some((schema.as_str(), table.as_str())),
        [db, schema, table] if db == database => Some((schema.as_str(), table.as_str())),
        _ => {
            return Err(at(
                "0A000",
                format!(
                    "cross-database references are not implemented: {}",
                    column_ref()
                ),
            ));
        }
    };
    if let Some((schema, table)) = table {
        if table != table_name {
            return Err(at(
                "42P01",
                format!("missing FROM-clause entry for table \"{table}\""),
            ));
        }
        if schema != table_schema {
            return Err(at(
                "42P01",
                format!(
                    "invalid reference to FROM-clause entry for table \"{table}\"\nDETAIL:  There is an entry for table \"{table}\", but it cannot be referenced from this part of the query."
                ),
            ));
        }
    }
    if schema.columns.iter().any(|entry| entry.name == column) {
        return Ok(());
    }
    if crate::select::SYSTEM_COLUMNS.contains(&column) {
        return Err(EngineError::Raised {
            sqlstate: "0A000".into(),
            message: "statistics creation on system columns is not supported".into(),
        });
    }
    let name = if qualifier.is_empty() {
        format!("\"{column}\"")
    } else {
        column_ref()
    };
    Err(at("42703", format!("column {name} does not exist")))
}
