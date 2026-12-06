//! `ALTER TABLE … ALTER COLUMN c SET STATISTICS n`: the column's
//! `attstattarget`, held as PostgreSQL 18.6 holds it — `-1` and `DEFAULT`
//! are the default, below -1 is refused, above 10000 is lowered with a
//! warning.

use alloc::borrow::Cow;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use spg_sql::ast::{AlterTableStatement, AlterTableTarget, Statement, TableLockMode};
use spg_storage::{StorageError, Table};

use crate::bind_names::exact_name;
use crate::table_locks::Target;
use crate::{Engine, EngineError, QueryResult, TxId};

const MAX_TARGET: i64 = 10_000;

pub(crate) fn alters_only_fillfactor(s: &AlterTableStatement) -> bool {
    !s.targets.is_empty()
        && s.targets
            .iter()
            .all(|target| matches!(target, AlterTableTarget::SetFillFactor(_)))
}

fn alters_only_mergeable_metadata(s: &AlterTableStatement) -> bool {
    use spg_sql::ast::AlterTableTarget as T;
    s.targets.iter().any(|target| {
        matches!(
            target,
            T::AlterColumnSetStatistics { .. } | T::ClusterOn { .. }
        )
    }) && s.targets.iter().all(|target| {
        matches!(
            target,
            T::SetFillFactor(_) | T::AlterColumnSetStatistics { .. } | T::ClusterOn { .. }
        )
    })
}

pub(crate) type TableMetadataChanges = BTreeMap<String, TableMetadataEdits>;

#[derive(Debug, Clone)]
pub(crate) struct TableMetadataEdits {
    table_at_edit: Arc<Table>,
    targets: BTreeMap<usize, Option<i16>>,
    cluster_selection_changed: bool,
}

impl TableMetadataEdits {
    pub(crate) fn matches_schema(&self, table: &Table) -> bool {
        core::ptr::eq(table.schema(), self.table_at_edit.schema())
    }

    pub(crate) fn apply(&self, table: &mut Table, cluster_index_oid: Option<i64>) {
        if !self.targets.is_empty() {
            let columns = &mut table.schema_mut().columns;
            for (&index, &target) in &self.targets {
                columns[index].stattarget = target;
            }
        }
        if self.cluster_selection_changed {
            table.set_cluster_index_oid(cluster_index_oid);
        }
    }

    pub(crate) fn set_table_at_edit(&mut self, table: Arc<Table>) {
        self.table_at_edit = table;
    }
}

impl Engine {
    pub(super) fn uses_mergeable_metadata_alter(&self, alter: &AlterTableStatement) -> bool {
        self.mvcc_inplace && !self.sess().speaks_mysql && alters_only_mergeable_metadata(alter)
    }

    pub(crate) fn metadata_alter_allows_concurrent_writes(&self, stmt: &Statement) -> bool {
        let Statement::AlterTable(alter) = stmt else {
            return false;
        };
        if !self.uses_mergeable_metadata_alter(alter) {
            return false;
        }
        let tx = self.own_open_tx().and_then(|tx| self.tx_catalogs.get(&tx));
        tx.is_none_or(|state| {
            self.metadata_alter_family(alter)
                .iter()
                .all(|table| !state.exclusive_tables.contains(table))
        })
    }

    fn metadata_alter_family(&self, alter: &AlterTableStatement) -> Vec<String> {
        let catalog = self.active_catalog();
        let Some(root) = catalog.get(&alter.name).map(|table| &table.schema().name) else {
            return Vec::new();
        };
        let mut family = alloc::vec![root.clone()];
        if !alter.only
            && alter
                .targets
                .iter()
                .any(|action| matches!(action, AlterTableTarget::AlterColumnSetStatistics { .. }))
        {
            family.extend(crate::partition::inheritance_descendants(catalog, root));
        }
        family
    }

    pub(crate) fn adjust_metadata_alter_locks(
        &self,
        stmt: &Statement,
        wanted: &mut Vec<(Target, TableLockMode)>,
    ) {
        if let Statement::AlterTable(alter) = stmt
            && self.uses_mergeable_metadata_alter(alter)
        {
            let metadata_lock = if self.metadata_alter_allows_concurrent_writes(stmt) {
                TableLockMode::ShareUpdateExclusive
            } else {
                TableLockMode::AccessExclusive
            };
            for (_, mode) in wanted.iter_mut() {
                if matches!(
                    *mode,
                    TableLockMode::ShareUpdateExclusive | TableLockMode::AccessExclusive
                ) {
                    *mode = metadata_lock;
                }
            }
            let catalog = self.active_catalog();
            wanted.extend(
                self.metadata_alter_family(alter)
                    .into_iter()
                    .skip(1)
                    .map(|key| (Target::Table(exact_name(catalog, &key)), metadata_lock)),
            );
            return;
        }
        if matches!(stmt, Statement::AlterTable(s) if alters_only_fillfactor(s)) {
            return;
        }
        let Some(tx) = self.own_open_tx().and_then(|tx| self.tx_catalogs.get(&tx)) else {
            return;
        };
        if tx.table_metadata.is_empty() {
            return;
        }
        let catalog = self.active_catalog();
        for (target, mode) in wanted {
            if let Target::Table(name) = target
                && *mode == TableLockMode::ShareUpdateExclusive
                && catalog
                    .get(name)
                    .is_some_and(|table| tx.table_metadata.contains_key(&table.schema().name))
            {
                // this DDL still installs its whole private table at COMMIT
                *mode = TableLockMode::ShareRowExclusive;
            }
        }
    }

    pub(super) fn alter_mergeable_metadata(
        &mut self,
        stmt: &AlterTableStatement,
    ) -> Result<QueryResult, EngineError> {
        let family = self.metadata_alter_family(stmt);
        let changes_cluster_selection = stmt
            .targets
            .iter()
            .any(|t| matches!(t, AlterTableTarget::ClusterOn { .. }));
        for action in &stmt.targets {
            self.exec_alter_table_subaction(&stmt.name, action.clone(), stmt.only)?;
        }
        if let Some(tx) = self.own_open_tx() {
            for (position, key) in family.into_iter().enumerate() {
                if let Some(table) = self.active_catalog().table_arc_by_key(&key) {
                    let targets = table.schema().columns.iter().enumerate()
                        .filter(|(_, col)| stmt.targets.iter().any(|target| {
                            matches!(target, AlterTableTarget::AlterColumnSetStatistics { column, .. }
                                if column.eq_ignore_ascii_case(&col.name))
                        }))
                        .map(|(index, col)| (index, col.stattarget))
                        .collect();
                    self.record_metadata_edits(
                        tx,
                        table,
                        targets,
                        position == 0 && changes_cluster_selection,
                    );
                }
            }
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    fn record_metadata_edits(
        &mut self,
        tx: TxId,
        table: Arc<Table>,
        targets: BTreeMap<usize, Option<i16>>,
        cluster_selection_changed: bool,
    ) {
        let key = &table.schema().name;
        if let Some(state) = self.tx_catalogs.get_mut(&tx)
            && !state.exclusive_tables.contains(key)
        {
            let edits =
                state
                    .table_metadata
                    .entry(key.clone())
                    .or_insert_with(|| TableMetadataEdits {
                        table_at_edit: table.clone(),
                        targets: BTreeMap::new(),
                        cluster_selection_changed: false,
                    });
            edits.targets.extend(targets);
            edits.cluster_selection_changed |= cluster_selection_changed;
            edits.table_at_edit = table;
        }
    }

    pub(crate) fn alter_column_set_statistics(
        &mut self,
        tbl: &str,
        column: &str,
        target: Option<i64>,
    ) -> Result<(), EngineError> {
        let target = match target {
            Some(n) if n < -1 => {
                return Err(EngineError::Raised {
                    sqlstate: Cow::Borrowed("22023"),
                    message: format!("statistics target {n} is too low"),
                });
            }
            None | Some(-1) => None,
            Some(n) if n > MAX_TARGET => {
                self.warning(String::from("lowering statistics target to 10000"));
                Some(MAX_TARGET)
            }
            Some(n) => Some(n),
        };
        let table = self.active_catalog_mut().get_mut(tbl).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: tbl.into() })
        })?;
        let Some(col) = table
            .schema_mut()
            .columns
            .iter_mut()
            .find(|c| c.name.eq_ignore_ascii_case(column))
        else {
            return Err(EngineError::Unsupported(format!(
                "column \"{column}\" of relation \"{}\" does not exist",
                spg_sql::namespace::relname(tbl)
            )));
        };
        col.stattarget = target.map(|n| i16::try_from(n).expect("within 0..=10000"));
        Ok(())
    }
}
