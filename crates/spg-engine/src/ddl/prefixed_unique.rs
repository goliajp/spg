//! A MySQL UNIQUE key with a column prefix, `UNIQUE (a(2), b)`, refuses two
//! rows that share the key's first characters, which a full-column unique
//! constraint would accept. It is built as the unique index
//! `CREATE UNIQUE INDEX … (a(2), b)` builds, in CREATE TABLE and in
//! ALTER TABLE … ADD alike; so is `ALTER TABLE … ADD KEY` over several
//! columns, which built its first column alone.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CreateIndexStatement, IndexColumnOrder, IndexMethod, TableConstraint};

use crate::{Engine, EngineError};

/// The columns and prefixes of a UNIQUE key that has a prefix.
pub(super) fn prefixed(
    tc: &TableConstraint,
) -> Option<(&Option<String>, &[String], &[Option<u32>])> {
    match tc {
        TableConstraint::Unique {
            name,
            columns,
            prefix_lengths,
            ..
        } if prefix_lengths.iter().any(Option::is_some) => Some((name, columns, prefix_lengths)),
        _ => None,
    }
}

impl Engine {
    /// Builds each prefixed UNIQUE key of a table just created.
    pub(super) fn install_prefixed_uniques(
        &mut self,
        table: &str,
        constraints: &[TableConstraint],
    ) -> Result<(), EngineError> {
        for tc in constraints {
            if let Some(key) = prefixed(tc) {
                self.add_mysql_key(table, key, true)?;
            }
        }
        Ok(())
    }

    /// Builds a key as CREATE [UNIQUE] INDEX would, named as MySQL names a
    /// key that was given no name.
    pub(super) fn add_mysql_key(
        &mut self,
        table: &str,
        (name, columns, prefixes): (&Option<String>, &[String], &[Option<u32>]),
        unique: bool,
    ) -> Result<(), EngineError> {
        let mysql = self.sess().speaks_mysql;
        let name = match name {
            Some(n) => n.clone(),
            None => {
                let t = self.active_catalog().get_by_key(table).ok_or_else(|| {
                    EngineError::Storage(spg_storage::StorageError::TableNotFound {
                        name: table.into(),
                    })
                })?;
                super::key_names::choose_key_name(t, table, columns, mysql)
            }
        };
        let extra = columns.len() - 1;
        let stmt = CreateIndexStatement {
            name,
            concurrently: false,
            key_order: IndexColumnOrder::default(),
            key_collation: None,
            table: String::from(table),
            table_qualified: true,
            only: false,
            column: columns[0].clone(),
            nulls_not_distinct: false,
            method: IndexMethod::BTree,
            if_not_exists: false,
            included_columns: Vec::new(),
            partial_predicate: None,
            expression: None,
            extra_columns: columns[1..].to_vec(),
            extra_orders: alloc::vec![IndexColumnOrder::default(); extra],
            extra_expressions: alloc::vec![None; extra],
            extra_collations: alloc::vec![None; extra],
            extra_opclasses: alloc::vec![None; extra],
            is_unique: unique,
            opclass: None,
            method_name: None,
            prefix_lengths: prefixes.to_vec(),
        };
        self.exec_create_index(stmt).map(|_| ())
    }
}
