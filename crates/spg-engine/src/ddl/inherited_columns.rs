//! The columns a table has from its parents.
//!
//! PostgreSQL counts, for each column of an inheritance child or a
//! partition, the parents it comes from (`attinhcount`), and records
//! whether the table declares it too (`attislocal`). A parent's
//! `DROP COLUMN` takes a child's column only when no other parent has it
//! and the child never declared it; `ALTER TABLE ONLY` leaves it, as the
//! child's own, in every child. The count is read off the parents as they
//! stand; the declaration is kept on the column
//! (`ColumnSchema::declared_locally`).

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType, PartitionRole, Table, TableSchema};

use crate::{Engine, EngineError};

/// The parents `t` names: its partitioned table, or the tables it
/// inherits from.
pub(crate) fn parents_of(t: &Table) -> Vec<&str> {
    match &t.schema().partition_role {
        Some(
            PartitionRole::Range { parent_name, .. }
            | PartitionRole::List { parent_name, .. }
            | PartitionRole::Hash { parent_name, .. }
            | PartitionRole::Default { parent_name },
        ) => alloc::vec![parent_name.as_str()],
        Some(PartitionRole::Inherits { parent_names }) => {
            parent_names.iter().map(String::as_str).collect()
        }
        _ => Vec::new(),
    }
}

/// How many of `t`'s parents other than `except` have a column `name`.
pub(crate) fn inherit_count(cat: &Catalog, t: &Table, name: &str, except: Option<&str>) -> usize {
    parents_of(t)
        .into_iter()
        .filter_map(|p| cat.get(p))
        .filter(|p| except.is_none_or(|e| p.schema().name != e))
        .filter(|p| p.schema().columns.iter().any(|c| c.name == name))
        .count()
}

/// Whether `t` has `col` of its own, with or without a parent's.
pub(crate) fn is_local(cat: &Catalog, t: &Table, col: &ColumnSchema) -> bool {
    col.declared_locally || inherit_count(cat, t, &col.name, None) == 0
}

fn type_conflict(what: &str, name: &str, a: DataType, b: DataType) -> EngineError {
    EngineError::Unsupported(alloc::format!(
        "{what} \"{name}\" has a type conflict\nDETAIL:  {} versus {}",
        crate::conversions::pg_type_name_for_error(a),
        crate::conversions::pg_type_name_for_error(b)
    ))
}

impl Engine {
    /// `CREATE TABLE … INHERITS (…)`: each parent's columns, in the order
    /// the parents are written, then the table's own. A name met twice is
    /// one column, and must have one type. NOT NULL and DEFAULT come with
    /// a column; PRIMARY KEY and UNIQUE do not.
    pub(super) fn merge_inherited_columns(
        &mut self,
        schema: &mut TableSchema,
        parents: &[String],
    ) -> Result<(), EngineError> {
        let mut merged: Vec<ColumnSchema> = Vec::new();
        for parent in parents {
            let Some(p) = self.active_catalog().get(parent) else {
                return Err(EngineError::Storage(
                    spg_storage::StorageError::TableNotFound {
                        name: parent.clone(),
                    },
                ));
            };
            for col in p.schema().columns.clone() {
                if let Some(seen) = merged
                    .iter()
                    .find(|c| c.name.eq_ignore_ascii_case(&col.name))
                {
                    self.notice(alloc::format!(
                        "merging multiple inherited definitions of column \"{}\"",
                        col.name
                    ));
                    if seen.ty != col.ty {
                        return Err(type_conflict(
                            "inherited column",
                            &col.name,
                            seen.ty,
                            col.ty,
                        ));
                    }
                    continue;
                }
                merged.push(ColumnSchema {
                    declared_locally: false,
                    ..col
                });
            }
        }
        for col in &schema.columns {
            let Some(at) = merged
                .iter()
                .position(|c| c.name.eq_ignore_ascii_case(&col.name))
            else {
                merged.push(col.clone());
                continue;
            };
            self.notice(alloc::format!(
                "merging column \"{}\" with inherited definition",
                col.name
            ));
            if merged[at].ty != col.ty {
                return Err(type_conflict("column", &col.name, merged[at].ty, col.ty));
            }
            merged[at].declared_locally = true;
        }
        schema.columns = merged;
        Ok(())
    }

    /// Mark `columns` of `table` as declared by it (`ALTER TABLE ONLY`
    /// dropping them from a parent, or `INHERIT` adopting a parent);
    /// `false` clears every column's mark (a table becoming a partition).
    pub(super) fn declare_columns(&mut self, table: &str, columns: &[String], declared: bool) {
        let Some(t) = self.active_catalog_mut().get_by_key_mut(table) else {
            return;
        };
        for c in &mut t.schema_mut().columns {
            if !declared || columns.contains(&c.name) {
                c.declared_locally = declared;
            }
        }
    }
}
