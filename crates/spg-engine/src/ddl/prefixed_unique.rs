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

/// A key's name, columns, prefixes and DESC flags.
pub(super) type Key<'a> = (
    &'a Option<String>,
    &'a [String],
    &'a [Option<u32>],
    &'a [bool],
);

/// A UNIQUE key that has a prefix or a DESC part, which a unique index keeps
/// and a uniqueness constraint does not.
pub(super) fn prefixed(tc: &TableConstraint) -> Option<Key<'_>> {
    match tc {
        TableConstraint::Unique {
            name,
            columns,
            prefix_lengths,
            descending,
            ..
        } if prefix_lengths.iter().any(Option::is_some) || descending.contains(&true) => {
            Some((name, columns, prefix_lengths, descending))
        }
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
        (name, columns, prefixes, descending): Key<'_>,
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
        let order = |k: usize| IndexColumnOrder {
            descending: descending.get(k).copied().unwrap_or(false),
            nulls_first: None,
        };
        let stmt = CreateIndexStatement {
            name,
            concurrently: false,
            key_order: order(0),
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
            extra_orders: (1..=extra).map(order).collect(),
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
