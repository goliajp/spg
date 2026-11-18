//! MySQL 9.7.2 refuses a TEXT or BLOB column as a whole key part: `ERROR
//! 1170 (42000) BLOB/TEXT column 'b' used in key specification without a
//! key length`. A `BINARY(n)` / `VARBINARY(n)`, stored as bytes like a
//! BLOB, is keyed whole.

use alloc::string::String;

use spg_sql::ast::{ColumnTypeName, CreateTableStatement, TableConstraint};
use spg_storage::{ColumnSchema, DataType};

use crate::EngineError;

fn refused(column: &str) -> EngineError {
    EngineError::Unsupported(alloc::format!(
        "BLOB/TEXT column '{column}' used in key specification without a key length"
    ))
}

/// The key parts named in `names` over `columns`, `prefixes` aligned (or
/// shorter where none was written).
pub(super) fn check_key(
    columns: &[ColumnSchema],
    names: &[String],
    prefixes: &[Option<u32>],
) -> Result<(), EngineError> {
    for (k, name) in names.iter().enumerate() {
        let text = columns
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))
            .is_some_and(|c| {
                (c.ty == DataType::Text
                    && c.inline_enum_variants.is_none()
                    && c.inline_set_variants.is_none())
                    || (c.ty == DataType::Bytes && c.mysql_binary.is_none())
            });
        if text && prefixes.get(k).copied().flatten().is_none() {
            return Err(refused(name));
        }
    }
    Ok(())
}

/// The key an `ALTER TABLE … ADD` constraint declares.
pub(super) fn check_constraint(
    columns: &[ColumnSchema],
    tc: &TableConstraint,
) -> Result<(), EngineError> {
    let (names, prefixes) = key_of(tc).unwrap_or((&[], &[]));
    check_key(columns, names, prefixes)
}

/// A key constraint's columns and their written prefixes.
fn key_of(tc: &TableConstraint) -> Option<(&[String], &[Option<u32>])> {
    match tc {
        TableConstraint::PrimaryKey { columns, .. } => Some((columns, &[])),
        TableConstraint::Unique {
            columns,
            prefix_lengths,
            ..
        }
        | TableConstraint::Index {
            columns,
            prefix_lengths,
            ..
        } => Some((columns, prefix_lengths)),
        _ => None,
    }
}

/// Every key a CREATE TABLE declares, on its columns as written.
pub(super) fn check_create_table(stmt: &CreateTableStatement) -> Result<(), EngineError> {
    let text = |name: &String| {
        stmt.columns.iter().any(|c| {
            c.name.eq_ignore_ascii_case(name)
                && ((c.ty == ColumnTypeName::Text
                    && c.inline_enum_variants.is_none()
                    && c.inline_set_variants.is_none())
                    || (c.ty == ColumnTypeName::Bytes && c.mysql_binary.is_none()))
        })
    };
    let inline = stmt
        .columns
        .iter()
        .filter(|c| c.is_primary_key || c.is_unique);
    if let Some(c) = inline.map(|c| &c.name).find(|n| text(n)) {
        return Err(refused(c));
    }
    for (columns, prefixes) in stmt.table_constraints.iter().filter_map(key_of) {
        for (k, name) in columns.iter().enumerate() {
            let prefix = prefixes.get(k).copied().flatten();
            if text(name) && prefix.is_none() {
                return Err(refused(name));
            }
            if let Some(n) = prefix {
                check_prefix(stmt, name, n)?;
            }
        }
    }
    Ok(())
}

/// A prefix of `n` on column `name` as written: a string or binary type
/// whose declared width it does not exceed (TEXT and BLOB have none), as
/// `CREATE INDEX` checks it.
fn check_prefix(stmt: &CreateTableStatement, name: &str, n: u32) -> Result<(), EngineError> {
    let Some(c) = stmt
        .columns
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(name))
    else {
        return Ok(());
    };
    let width = match c.ty {
        ColumnTypeName::Varchar(w) | ColumnTypeName::Char(w) => Some(w),
        ColumnTypeName::Bytes => c.mysql_binary.map(|(len, _)| len),
        ColumnTypeName::Text => None,
        _ => Some(0),
    };
    if width.is_some_and(|w| n > w) {
        return Err(EngineError::Unsupported(String::from(
            super::index_prefix::INCORRECT,
        )));
    }
    Ok(())
}
