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

/// A MySQL PRIMARY KEY with a column prefix, `PRIMARY KEY (a(4))`, which keys
/// the prefix: its columns and prefixes.
pub(super) fn prefixed_primary(tc: &TableConstraint) -> Option<(&[String], &[Option<u32>])> {
    match tc {
        TableConstraint::PrimaryKey {
            columns,
            prefix_lengths,
            ..
        } if prefix_lengths.iter().any(Option::is_some) => Some((columns, prefix_lengths)),
        _ => None,
    }
}

/// A prefixed UNIQUE or PRIMARY KEY, built once its table exists.
pub(super) fn built_later(tc: &TableConstraint) -> bool {
    prefixed(tc).is_some() || prefixed_primary(tc).is_some()
}

/// A prefix as long as its column is the column, as MySQL records it.
pub(super) fn drop_whole_prefixes(tc: &mut TableConstraint, width: impl Fn(&str) -> Option<u32>) {
    if let TableConstraint::PrimaryKey {
        columns,
        prefix_lengths,
        ..
    } = tc
    {
        for (c, p) in columns.iter().zip(prefix_lengths.iter_mut()) {
            if p.is_some() && *p == width(c) {
                *p = None;
            }
        }
        if prefix_lengths.iter().all(Option::is_none) {
            prefix_lengths.clear();
        }
    }
}

/// [`drop_whole_prefixes`] over the keys of a table being created.
pub(super) fn drop_whole_prefixes_in(stmt: &mut spg_sql::ast::CreateTableStatement) {
    use spg_sql::ast::ColumnTypeName as T;
    let widths: Vec<(String, Option<u32>)> = (stmt.columns.iter())
        .map(|c| {
            (
                c.name.clone(),
                if let T::Varchar(n) | T::Char(n) = c.ty {
                    Some(n)
                } else {
                    None
                },
            )
        })
        .collect();
    let width = |c: &str| {
        widths
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(c))
            .and_then(|w| w.1)
    };
    for tc in &mut stmt.table_constraints {
        drop_whole_prefixes(tc, width);
    }
}

/// [`drop_whole_prefixes`] over a key added to table `t`.
pub(super) fn drop_whole_prefixes_of(tc: &mut TableConstraint, t: &spg_storage::Table) {
    use spg_storage::DataType as T;
    let width = |c: &str| match t
        .schema()
        .columns
        .iter()
        .find(|k| k.name.eq_ignore_ascii_case(c))?
        .ty
    {
        T::Varchar(n) | T::Char(n) => Some(n),
        _ => None,
    };
    drop_whole_prefixes(tc, width);
}

impl Engine {
    /// A key added to an existing table, built when it is a prefixed PRIMARY
    /// KEY (a prefix as long as its column dropped first); `None` otherwise.
    pub(super) fn add_if_prefixed_primary(
        &mut self,
        table: &str,
        tc: &mut TableConstraint,
    ) -> Option<Result<(), EngineError>> {
        if let Some(t) = self.active_catalog().get(table) {
            drop_whole_prefixes_of(tc, t);
        }
        let (columns, prefixes) = prefixed_primary(tc)?;
        let (columns, prefixes) = (columns.to_vec(), prefixes.to_vec());
        Some(self.add_prefixed_primary(table, (&columns, &prefixes)))
    }

    /// A prefixed PRIMARY KEY: its columns NOT NULL, and the unique index
    /// keying their prefixes named PRIMARY, as MySQL names it.
    pub(super) fn add_prefixed_primary(
        &mut self,
        table: &str,
        (columns, prefixes): (&[String], &[Option<u32>]),
    ) -> Result<(), EngineError> {
        // refused while a row holds NULL, as SET NOT NULL is
        for c in columns {
            self.alter_column_set_not_null(table, c.clone(), None, false)?;
        }
        let name = Some(String::from("PRIMARY"));
        self.add_mysql_key(table, (&name, columns, prefixes, &[]), true)
    }

    /// MySQL's `DROP PRIMARY KEY`: the primary-key constraint, or the index a
    /// prefixed one is; with neither, `index "PRIMARY" does not exist`,
    /// which reads as MySQL's 1091 `Can't DROP 'PRIMARY'`. Its columns stay
    /// NOT NULL.
    pub(super) fn alter_drop_primary_key(&mut self, table: &str) -> Result<(), EngineError> {
        let t = self.active_catalog().get(table).ok_or_else(|| {
            EngineError::Storage(spg_storage::StorageError::TableNotFound { name: table.into() })
        })?;
        let rel = spg_sql::namespace::relname(table);
        // an AUTO_INCREMENT column must stay a key's first column, as MySQL requires
        let keyed_elsewhere = |pos: usize| {
            (t.schema().uniqueness_constraints.iter())
                .any(|uc| !uc.is_primary_key && uc.columns.first() == Some(&pos))
                || (t.indices().iter()).any(|i| {
                    i.column_position == pos
                        && !i.constraint_backing
                        && !i.constraint_internal
                        && spg_sql::namespace::bare_of(&i.name) != "PRIMARY"
                })
        };
        let auto = t.schema().columns.iter().position(|c| c.auto_increment);
        if auto.is_some_and(|pos| !keyed_elsewhere(pos)) {
            return Err(EngineError::Unsupported(String::from(
                "Incorrect table definition; there can be only one auto column and it must be defined as a key",
            )));
        }
        let constraint = (t.schema().uniqueness_constraints.iter()).find(|uc| uc.is_primary_key);
        if let Some(uc) = constraint {
            let name = (uc.name.clone())
                .unwrap_or_else(|| crate::system_catalog::pg_unique_conname(t, uc, rel));
            return self.alter_drop_foreign_key(table, name, false);
        }
        let index = (t.indices().iter())
            .find(|i| i.is_unique && spg_sql::namespace::bare_of(&i.name) == "PRIMARY");
        let name = index.map_or_else(|| String::from("PRIMARY"), |i| i.name.clone());
        self.exec_drop_index(name, false, Some(String::from(table)))
            .map(|_| ())
    }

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
            if let Some(key) = prefixed_primary(tc) {
                self.add_prefixed_primary(table, key)?;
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
