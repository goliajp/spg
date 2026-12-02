//! SHOW CREATE TABLE, as MySQL 9.7 writes a table back: mysqldump
//! round-trips a schema through it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, Row, StorageError, Table, Value};

use super::{column_text, key_order};
use crate::{Engine, EngineError, QueryResult};

impl Engine {
    /// The first column echoes the statement's spelling of the name, the DDL
    /// has the stored one.
    pub(crate) fn exec_show_create_table(&self, written: &str) -> Result<QueryResult, EngineError> {
        let t = self.active_catalog().get(written).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound {
                name: written.into(),
            })
        })?;
        let columns = alloc::vec![
            ColumnSchema::new("Table", DataType::Text, false),
            ColumnSchema::new("Create Table", DataType::Text, false),
        ];
        let rows = alloc::vec![Row::new(alloc::vec![
            Value::text(String::from(spg_sql::namespace::bare_of(written))),
            Value::text(self.create_table_text(t)?),
        ])];
        Ok(QueryResult::Rows { columns, rows })
    }

    fn create_table_text(&self, t: &Table) -> Result<String, EngineError> {
        let name = spg_storage::shown_relname(&t.schema().name);
        let temporary = spg_sql::namespace::bare_of(&t.schema().name)
            .starts_with(spg_storage::Catalog::TEMP_NAME_MARKER);
        let cols = &t.schema().columns;
        let collation = crate::mysql_decl::table_collation(t);
        let mut lines: Vec<String> = (cols.iter())
            .map(|c| column_text::definition(c, cols, collation))
            .collect();
        // in SHOW INDEX's order
        let keys = key_order::shown_order(self.active_catalog(), t);
        lines.extend(keys.iter().map(|k| key(t, k)));
        // MySQL always names a foreign key here, `<table>_ibfk_<n>` when it was given no name
        for (n, fk) in t.schema().foreign_keys.iter().enumerate() {
            lines.push(alloc::format!(
                "  CONSTRAINT {} {}",
                column_text::name(&crate::mysql_fk_text::fk_name(fk, name, n)),
                crate::mysql_fk_text::fk_clause(self.active_catalog(), t, fk)
            ));
        }
        for (n, clause) in crate::mysql_expr_text::check_clauses(t, name)? {
            let n = column_text::name(&n);
            lines.push(alloc::format!("  CONSTRAINT {n} CHECK ({clause})"));
        }
        Ok(alloc::format!(
            "CREATE {}TABLE {} (\n{}\n) ENGINE=InnoDB{}{}",
            if temporary { "TEMPORARY " } else { "" },
            column_text::name(name),
            lines.join(",\n"),
            // the next value the table hands out, once it has handed out one
            (self.mysql_next_auto(name).filter(|n| *n > 1))
                .map_or_else(String::new, |n| alloc::format!(" AUTO_INCREMENT={n}")),
            options(t, collation)
        ))
    }
}

/// ` DEFAULT CHARSET=… COLLATE=… COMMENT='…'`: a character set's default
/// collation is not written, but for utf8mb4's.
fn options(t: &Table, collation: &str) -> String {
    let set = crate::mysql_decl::charset_of(collation);
    let implied = crate::collate::charset_default_collation(set) == Some(collation);
    let mut out = alloc::format!(" DEFAULT CHARSET={set}");
    if !implied || set == "utf8mb4" {
        out.push_str(&alloc::format!(" COLLATE={collation}"));
    }
    let comment = t.schema().mysql_options.comment.as_ref();
    out.push_str(&column_text::comment(comment, " COMMENT="));
    out
}

/// A key's line; its column list has no space after the comma, where a
/// FOREIGN KEY's has one.
fn key(t: &Table, key: &crate::system_catalog::CatalogIndex) -> String {
    let stored = t.indices().iter().find(|i| i.name == key.key_name);
    let parts = stored.map_or_else(
        || {
            let cols = key.columns.iter().map(|&p| {
                (t.schema().columns.get(p))
                    .map_or_else(|| alloc::format!("col{p}"), |c| column_text::name(&c.name))
            });
            cols.collect::<Vec<_>>().join(",")
        },
        |i| key_parts(t, i),
    );
    let name = crate::system_catalog::mysql_index_name(key);
    if name == "PRIMARY" {
        return alloc::format!("  PRIMARY KEY ({parts})");
    }
    let kw = match (key.is_unique, key_order::fulltext(t, key)) {
        (true, _) => "UNIQUE KEY",
        (false, true) => "FULLTEXT KEY",
        (false, false) => "KEY",
    };
    alloc::format!("  {kw} {} ({parts})", column_text::name(&name))
}

/// An index's key columns, each with its declared prefix and order, as
/// MySQL 9.7 lists them: `` `a`(4),`b` DESC ``.
fn key_parts(t: &spg_storage::Table, idx: &spg_storage::Index) -> String {
    let positions =
        core::iter::once(idx.column_position).chain(idx.extra_column_positions.iter().copied());
    let parts = positions.enumerate().map(|(k, p)| {
        let name = t
            .schema()
            .columns
            .get(p)
            .map_or_else(|| alloc::format!("col{p}"), |c| c.name.clone());
        let prefix = idx
            .part_prefix(k)
            .map_or_else(String::new, |n| alloc::format!("({n})"));
        let desc = if idx.part_descending(k) { " DESC" } else { "" };
        alloc::format!("{}{prefix}{desc}", column_text::name(&name))
    });
    parts.collect::<Vec<_>>().join(",")
}
