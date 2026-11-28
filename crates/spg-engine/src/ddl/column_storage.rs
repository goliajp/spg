//! A column's `STORAGE` and `COMPRESSION`, held as PostgreSQL 18.6 holds
//! them (`attstorage`, `attcompression`): written in `CREATE TABLE` or set
//! by `ALTER COLUMN`, `DEFAULT` the type's own. A type of fixed length is
//! stored only `PLAIN` and takes no compression. `SET STORAGE` reaches the
//! inheritance children, `SET COMPRESSION` the named table alone.

use alloc::borrow::Cow;
use alloc::format;

use spg_storage::{Catalog, ColumnSchema, StorageError};

use crate::{Engine, EngineError};

fn invalid(what: &str, name: &str) -> EngineError {
    EngineError::Raised {
        sqlstate: Cow::Borrowed("22023"),
        message: format!("invalid {what} \"{name}\""),
    }
}

/// The `attstorage` letter `name` asks for; `None` for the type's own.
pub(crate) fn storage_code(name: Option<&str>) -> Result<Option<u8>, EngineError> {
    let Some(name) = name else { return Ok(None) };
    Ok(Some(match name.to_ascii_lowercase().as_str() {
        "plain" => b'p',
        "external" => b'e',
        "extended" => b'x',
        "main" => b'm',
        "default" => return Ok(None),
        _ => return Err(invalid("storage type", name)),
    }))
}

/// The `attcompression` letter `name` asks for; `None` for the default.
pub(crate) fn compression_code(name: Option<&str>) -> Result<Option<u8>, EngineError> {
    let Some(name) = name else { return Ok(None) };
    Ok(Some(match name.to_ascii_lowercase().as_str() {
        "pglz" => b'p',
        "lz4" => b'l',
        "default" => return Ok(None),
        _ => return Err(invalid("compression method", name)),
    }))
}

/// A letter as the catalog shows it.
pub(crate) fn letter(code: u8) -> &'static str {
    match code {
        b'p' => "p",
        b'e' => "e",
        b'm' => "m",
        b'l' => "l",
        _ => "x",
    }
}

/// `col`'s storage and compression, refused where its type is of fixed length.
pub(crate) fn check(cat: &Catalog, col: &ColumnSchema) -> Result<(), EngineError> {
    if col.storage.is_none_or(|s| s == b'p') && col.compression.is_none() {
        return Ok(());
    }
    let oid = crate::system_catalog::attr_type_oid(cat, col);
    if crate::system_catalog::user_types::layout_of_oid(cat, oid).3 != "p" {
        return Ok(());
    }
    let ty = match crate::user_type_arrays::column_user_type(cat, col) {
        Some((key, false)) => alloc::string::String::from(spg_sql::namespace::relname(key)),
        _ => crate::conversions::pg_type_name_for_error(col.ty),
    };
    let message = if col.compression.is_some() {
        format!("column data type {ty} does not support compression")
    } else {
        format!("column data type {ty} can only have storage PLAIN")
    };
    Err(EngineError::Raised {
        sqlstate: Cow::Borrowed("0A000"),
        message,
    })
}

impl Engine {
    /// `ALTER COLUMN column SET { STORAGE | COMPRESSION } name` on `tbl` alone.
    pub(crate) fn alter_column_set_storage(
        &mut self,
        tbl: &str,
        column: &str,
        compression: bool,
        name: Option<&str>,
    ) -> Result<(), EngineError> {
        let code = if compression {
            compression_code(name)?
        } else {
            storage_code(name)?
        };
        let cat = self.active_catalog();
        let table = cat.get(tbl).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: tbl.into() })
        })?;
        let Some(at) =
            (table.schema().columns.iter()).position(|c| c.name.eq_ignore_ascii_case(column))
        else {
            return Err(EngineError::Unsupported(format!(
                "column \"{column}\" of relation \"{}\" does not exist",
                spg_sql::namespace::relname(tbl)
            )));
        };
        let mut col = table.schema().columns[at].clone();
        if compression {
            col.compression = code;
        } else {
            col.storage = code;
        }
        check(cat, &col)?;
        let table = self.active_catalog_mut().get_mut(tbl).expect("found above");
        table.schema_mut().columns[at] = col;
        Ok(())
    }
}
