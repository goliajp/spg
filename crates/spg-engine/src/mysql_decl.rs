//! The character sets and collations a MySQL CREATE or ALTER TABLE names:
//! checked, and a string column that names none given its table's.

use alloc::boxed::Box;
use alloc::string::String;

use spg_sql::ast::{Collation, ColumnDef, ColumnTypeName, CreateTableStatement};
use spg_sql::mysql_column::{MysqlColumn, MysqlLobSize, MysqlTableOptions};
use spg_storage::ColumnSchema;

use crate::EngineError;
use crate::collate::{
    MYSQL_DEFAULT_CONNECTION_COLLATION as DEFAULT, charset_default_collation,
    mysql_charset_of_collation, unknown_collation_error,
};

/// `utf8` is what MySQL 9.7 calls `utf8mb3`.
fn charset_name(written: &str) -> String {
    let name = written.to_ascii_lowercase();
    if name == "utf8" {
        "utf8mb3".into()
    } else {
        name
    }
}

/// The collation `CHARACTER SET charset COLLATE collation` names; `None`
/// when neither was written.
pub(crate) fn collation_of(
    charset: Option<&str>,
    collation: Option<&str>,
) -> Result<Option<String>, EngineError> {
    let of_charset = match charset {
        None => None,
        Some(written) => {
            let name = charset_name(written);
            let Some(default) = charset_default_collation(&name) else {
                return Err(EngineError::Unsupported(alloc::format!(
                    "Unknown character set: '{written}'"
                )));
            };
            Some((name, default))
        }
    };
    let Some(written) = collation else {
        return Ok(of_charset.map(|(_, default)| default.into()));
    };
    let name = written.to_ascii_lowercase();
    if !spg_sql::charset::is_mysql_collation(&name) {
        return Err(unknown_collation_error(written, true));
    }
    if let Some((set, _)) = of_charset
        && mysql_charset_of_collation(&name).is_some_and(|c| c != set)
    {
        return Err(EngineError::Unsupported(alloc::format!(
            "COLLATION '{name}' is not valid for CHARACTER SET '{set}'"
        )));
    }
    Ok(Some(name))
}

/// The most bytes a character of `charset` takes.
pub(crate) fn char_bytes(charset: &str) -> u32 {
    match charset {
        "utf8mb4" | "utf16" | "utf16le" | "utf32" | "gb18030" => 4,
        "utf8mb3" | "ujis" | "eucjpms" => 3,
        "ucs2" | "big5" | "cp932" | "euckr" | "gb2312" | "gbk" | "sjis" => 2,
        _ => 1,
    }
}

/// The character set of a collation, the server's for one MySQL has not.
pub(crate) fn charset_of(collation: &str) -> &'static str {
    mysql_charset_of_collation(collation).unwrap_or("utf8mb4")
}

/// A column definition as it is stored in a table whose collation is `table`.
pub(crate) fn column(c: &mut ColumnDef, table: &str) -> Result<(), EngineError> {
    let listed = c.inline_enum_variants.is_some() || c.inline_set_variants.is_some();
    let string = listed
        || (c.user_type_ref.is_none()
            && matches!(
                c.ty,
                ColumnTypeName::Text | ColumnTypeName::Varchar(_) | ColumnTypeName::Char(_)
            ));
    c.mysql.empty = !listed && matches!(c.ty, ColumnTypeName::Varchar(0) | ColumnTypeName::Char(0))
        || c.mysql_binary.is_some_and(|(len, _)| len == 0);
    let mut own = collation_of(c.mysql.charset.as_deref(), c.collation_name.as_deref())?;
    if c.mysql.bin && c.collation_name.is_none() {
        own = Some(alloc::format!(
            "{}_bin",
            charset_of(own.as_deref().unwrap_or(table))
        ));
    }
    c.mysql.own_charset = own.is_some() && string;
    let collation = own.unwrap_or_else(|| table.into());
    if string && !listed && collation == "binary" {
        c.mysql_binary = match c.ty {
            ColumnTypeName::Varchar(n) => Some((n, false)),
            ColumnTypeName::Char(n) => Some((n, true)),
            _ => None,
        };
        c.ty = ColumnTypeName::Bytes;
        c.mysql.own_charset = false;
    }
    if let Some(n) = c.mysql.lob_len.take() {
        let bytes = if c.ty == ColumnTypeName::Text {
            char_bytes(charset_of(&collation))
        } else {
            1
        };
        c.mysql.size = Some(MysqlLobSize::holding(u64::from(n) * u64::from(bytes)));
    }
    let kept =
        string && c.ty != ColumnTypeName::Bytes && (c.mysql.own_charset || collation != DEFAULT);
    c.collation_explicit = kept;
    c.collation = if kept {
        Collation::from_collation_name(&collation)
    } else {
        Collation::Binary
    };
    c.collation_name = kept.then_some(collation);
    Ok(())
}

/// What a stored column keeps of `m`; nothing for one that says nothing.
pub(crate) fn kept(mut m: MysqlColumn) -> Option<Box<MysqlColumn>> {
    m.charset = None;
    m.bin = false;
    m.says_null = false;
    (m != MysqlColumn::default()).then(|| Box::new(m))
}

/// `collation` as a table keeps it: `None` is the server's default.
fn stored(collation: String) -> Option<String> {
    (collation != DEFAULT).then_some(collation)
}

/// The collation a table's new string columns take.
pub(crate) fn table_collation(t: &spg_storage::Table) -> &str {
    let kept = t.schema().mysql_options.collation.as_deref();
    kept.unwrap_or(DEFAULT)
}

/// `database` is the collation of the database the table is made in.
pub(crate) fn create_table(
    stmt: &mut CreateTableStatement,
    database: &str,
) -> Result<(), EngineError> {
    let options = &mut stmt.mysql_options;
    let collation = collation_of(options.charset.as_deref(), options.collation.as_deref())?
        .unwrap_or_else(|| database.into());
    (stmt.columns.iter_mut()).try_for_each(|c| column(c, &collation))?;
    let null = |n: &String| {
        let mut cols = stmt.columns.iter();
        cols.any(|c| c.name.eq_ignore_ascii_case(n) && c.mysql.says_null)
    };
    if (stmt.table_constraints.iter()).any(|k| {
        matches!(k, spg_sql::ast::TableConstraint::PrimaryKey { columns, .. } if columns.iter().any(null))
    }) {
        return Err(crate::mysql_table_rules::null_in_primary_key());
    }
    *options = MysqlTableOptions {
        charset: None,
        collation: stored(collation),
        comment: options.comment.take().filter(|c| !c.is_empty()),
    };
    Ok(())
}

impl crate::Engine {
    /// Changes what MySQL said of a column beside its type; a PostgreSQL
    /// session says nothing.
    pub(crate) fn mark_mysql_column(
        &mut self,
        tbl: &str,
        column: &str,
        change: impl FnOnce(&mut MysqlColumn),
    ) {
        if !self.sess().speaks_mysql {
            return;
        }
        let table = self.active_catalog_mut().get_mut(tbl);
        let cols = table.map(|t| &mut t.schema_mut().columns);
        let col = cols.and_then(|c| c.iter_mut().find(|c| c.name.eq_ignore_ascii_case(column)));
        if let Some(col) = col {
            let mut m = col.mysql.take().map_or_else(MysqlColumn::default, |m| *m);
            change(&mut m);
            col.mysql = kept(m);
        }
    }

    /// `ALTER COLUMN c SET {VISIBLE | INVISIBLE}`.
    pub(crate) fn alter_column_visible(
        &mut self,
        tbl: &str,
        column: &str,
        visible: bool,
    ) -> Result<(), EngineError> {
        self.mark_mysql_column(tbl, column, |m| m.invisible = !visible);
        Ok(())
    }

    /// `ALTER TABLE … [DEFAULT] CHARACTER SET … COLLATE … COMMENT …`.
    pub(crate) fn alter_mysql_options(
        &mut self,
        tbl: &str,
        o: MysqlTableOptions,
    ) -> Result<(), EngineError> {
        let collation = collation_of(o.charset.as_deref(), o.collation.as_deref())?;
        let t = self.active_catalog_mut().get_mut(tbl).ok_or_else(|| {
            EngineError::Storage(spg_storage::StorageError::TableNotFound { name: tbl.into() })
        })?;
        let kept = &mut t.schema_mut().mysql_options;
        if let Some(c) = collation {
            kept.collation = stored(c);
        }
        if let Some(c) = o.comment {
            kept.comment = (!c.is_empty()).then_some(c);
        }
        Ok(())
    }

    /// `CONVERT TO CHARACTER SET`: the table's collation, and that of every
    /// string column there is.
    pub(crate) fn alter_convert_charset(
        &mut self,
        tbl: &str,
        charset: &str,
        collate: Option<&str>,
    ) -> Result<(), EngineError> {
        let collation = collation_of(Some(charset), collate)?.unwrap_or_default();
        let t = self.active_catalog_mut().get_mut(tbl).ok_or_else(|| {
            EngineError::Storage(spg_storage::StorageError::TableNotFound { name: tbl.into() })
        })?;
        for c in &mut t.schema_mut().columns {
            if crate::system_catalog::mysql_is_character_type(c) {
                set_collation(c, &collation);
            }
        }
        t.schema_mut().mysql_options.collation = stored(collation);
        Ok(())
    }
}

/// A column given `collation`, which an index over it then reads.
pub(crate) fn set_collation(c: &mut ColumnSchema, collation: &str) {
    c.collation = match Collation::from_collation_name(collation) {
        Collation::Binary => spg_storage::Collation::Binary,
        Collation::CaseInsensitive => spg_storage::Collation::CaseInsensitive,
    };
    let own = c.mysql.as_ref().is_some_and(|m| m.own_charset);
    c.collation_name = (own || collation != DEFAULT).then(|| collation.into());
}
