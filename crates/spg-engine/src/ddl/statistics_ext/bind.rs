//! Bind written statistics columns against the target relation.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, SrcToken, StatisticsCast, StatisticsKey};
use spg_sql::namespace::split_key;
use spg_storage::{Catalog, ColumnSchema, DataType, TableSchema};

use crate::EngineError;

fn bind_parenthesized_column<'a>(
    schema: &'a TableSchema,
    database: &str,
    qualifier: &[String],
    column: &str,
    token: SrcToken,
) -> Result<&'a ColumnSchema, EngineError> {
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
    if let Some(entry) = schema.columns.iter().find(|entry| entry.name == column) {
        return Ok(entry);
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

pub(super) fn bind_statistics_expression(
    cat: &Catalog,
    schema: &TableSchema,
    database: &str,
    key: &StatisticsKey,
) -> Result<(), EngineError> {
    match key {
        StatisticsKey::Name(_) => Ok(()),
        StatisticsKey::Parenthesized {
            qualifier,
            name,
            token,
        } => {
            bind_parenthesized_column(schema, database, qualifier, name, *token)?;
            Ok(())
        }
        StatisticsKey::Cast {
            qualifier,
            name,
            targets,
            column_token,
            token,
            ..
        } => {
            let column =
                bind_parenthesized_column(schema, database, qualifier, name, *column_token)?;
            let oid = crate::system_catalog::attr_type_oid(cat, column);
            if targets
                .iter()
                .any(|target| !is_identity_cast(cat, column, oid, target))
            {
                return Err(unsupported_expression(*token));
            }
            Ok(())
        }
    }
}

fn unsupported_expression(token: SrcToken) -> EngineError {
    EngineError::At {
        inner: Box::new(EngineError::Raised {
            sqlstate: "42601".into(),
            message: "CREATE STATISTICS supports only plain column keys".into(),
        }),
        token,
    }
}

fn is_identity_cast(cat: &Catalog, column: &ColumnSchema, oid: i64, cast: &StatisticsCast) -> bool {
    use crate::system_catalog::{column_atttypmod, pg_type_oid};

    let Some((target, typmod)) = identity_target(&cast.target) else {
        return false;
    };
    // a storage type is also used for domains and some other user types
    oid == pg_type_oid(target)
        && column.ty == target
        && column_atttypmod(column) == typmod
        && cast
            .unqualified_name
            .as_deref()
            .is_none_or(|name| cat.user_type_key(name).is_none())
}

fn identity_target(cast: &CastTarget) -> Option<(DataType, i32)> {
    use crate::system_catalog::pg_atttypmod;

    let mut temporal = None;
    let target = match cast {
        CastTarget::Uuid => DataType::Uuid,
        CastTarget::Bytea => DataType::Bytes,
        CastTarget::Named(name) => match crate::conversions::type_name_to_data_type(name)? {
            DataType::Varchar(_) => DataType::Varchar(declared_varchar_length(name)?),
            target @ (DataType::Timestamp | DataType::Timestamptz) => {
                temporal = Some(crate::eval::cast::temporal_typmod(name).filter(|n| *n <= 6)?);
                target
            }
            target => target,
        },
        target => crate::orderby::cast_target_type(target)?,
    };
    Some((
        target,
        temporal.map_or_else(|| pg_atttypmod(target), i32::from),
    ))
}

fn declared_varchar_length(name: &str) -> Option<u32> {
    const MAX_VARCHAR_LENGTH: u32 = 10_485_760;

    // compare declared modifiers even when the runtime cast treats a wide target as unbounded
    let length = name
        .strip_prefix("varchar(")?
        .strip_suffix(')')?
        .parse()
        .ok()?;
    (1..=MAX_VARCHAR_LENGTH).contains(&length).then_some(length)
}
