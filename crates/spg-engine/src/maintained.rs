//! The relations a VACUUM or ANALYZE names, resolved as PostgreSQL 18.6
//! resolves them: every name before any work, so a missing one is the
//! error and nothing has been done; then each one's column list when it
//! is analysed, so the tables before a bad list are analysed already.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{MaintainedRelation, MysqlTableOperation};
use spg_sql::namespace::{bare_of, database_of, is_qualified, schema_of};
use spg_storage::{ColumnSchema, DataType, Row, StorageError, Value};

use crate::{Engine, EngineError, QueryResult};

struct MysqlMaintenanceResult {
    tables: Vec<(String, Vec<String>)>,
    rows: Vec<Row<'static>>,
}

impl Engine {
    /// Each named table's key, a partitioned one's partitions before it,
    /// with the columns its list names. In the list's order: a system
    /// relation draws its warning and is left out, a missing name is the
    /// error, and a table the role may not maintain is skipped with a
    /// warning (`verb` is what it was not).
    pub(crate) fn maintained_tables(
        &mut self,
        relations: &[MaintainedRelation],
        verb: &str,
    ) -> Result<Vec<(String, Vec<String>)>, EngineError> {
        let mut out = Vec::new();
        for r in relations {
            if let Some(sys) = self.system_relation(&r.name) {
                self.maintain_answer(&sys, verb);
                continue;
            }
            let cat = self.active_catalog();
            let Some(key) = cat.get(&r.name).map(|t| t.schema().name.clone()) else {
                return Err(EngineError::Storage(StorageError::TableNotFound {
                    name: r.name.clone(),
                }));
            };
            let keys = crate::rel_estimates::partitions_first(cat, key);
            for key in self.maintainable(keys, verb) {
                out.push((key, r.columns.clone()));
            }
        }
        Ok(out)
    }

    /// A column list naming a column `key` lacks, or one twice, is refused.
    pub(crate) fn check_analyzed_columns(
        &self,
        key: &str,
        columns: &[String],
    ) -> Result<(), EngineError> {
        let refused = |sqlstate: &'static str, message: String| EngineError::Raised {
            sqlstate: Cow::Borrowed(sqlstate),
            message,
        };
        let rel = spg_sql::namespace::relname(key);
        let Some(t) = self.active_catalog().get_by_key(key) else {
            return Ok(());
        };
        for (i, c) in columns.iter().enumerate() {
            if !t.schema().columns.iter().any(|tc| tc.name == *c) {
                let message = alloc::format!("column \"{c}\" of relation \"{rel}\" does not exist");
                return Err(refused("42703", message));
            }
            if columns[..i].contains(c) {
                let message =
                    alloc::format!("column \"{c}\" of relation \"{rel}\" appears more than once");
                return Err(refused("42701", message));
            }
        }
        Ok(())
    }

    /// ANALYZE each table in turn, its column list checked first; `whole`
    /// when no table was named. Answers how many were analysed.
    pub(crate) fn analyze_tables(
        &mut self,
        tables: &[(String, Vec<String>)],
        whole: bool,
    ) -> Result<usize, EngineError> {
        let now_us = self.clock.map(|f| f());
        for (key, columns) in tables {
            self.check_analyzed_columns(key, columns)?;
            self.analyze_one_table(key, columns)?;
            // the count PostgreSQL 18 reports beside the stamp, and the
            // reset of `n_mod_since_analyze` that gives it meaning
            self.note_analyze(key, now_us, columns.is_empty());
        }
        // new statistics: the plans over these tables are made again, every
        // plan after a bare ANALYZE
        if !tables.is_empty() {
            self.world.statistics.bump_version();
            if whole {
                let epoch = self.bump_plan_epoch();
                for bag in self.all_sessions_mut() {
                    bag.plan_cache.clear();
                    bag.saw_plan_epoch(epoch);
                }
            } else {
                for (key, _) in tables {
                    self.evict_plans_referencing(key);
                }
            }
        }
        Ok(tables.len())
    }

    /// MySQL table maintenance reports one verdict per written name.
    pub(crate) fn mysql_maintain(
        &mut self,
        operation: MysqlTableOperation,
        targets: &[MaintainedRelation],
    ) -> Result<QueryResult, EngineError> {
        if operation == MysqlTableOperation::Flush {
            return self.mysql_flush_tables(targets);
        }
        let session_db = String::from(self.session_param("spg.database").unwrap_or("spg"));
        let mut tables = Vec::new();
        let mut rows = Vec::new();
        for target in targets {
            let result = self.mysql_maintenance_target(operation, target, &session_db)?;
            tables.extend(result.tables);
            rows.extend(result.rows);
        }
        if operation == MysqlTableOperation::Optimize {
            for (key, _) in &tables {
                self.vacuum_one_table(key);
            }
        }
        if matches!(
            operation,
            MysqlTableOperation::Analyze | MysqlTableOperation::Optimize
        ) {
            self.analyze_tables(&tables, false)?;
        }
        let columns = ["Table", "Op", "Msg_type", "Msg_text"]
            .iter()
            .map(|n| ColumnSchema::new(*n, DataType::Text, false))
            .collect();
        Ok(QueryResult::Rows { columns, rows })
    }

    fn mysql_maintenance_target(
        &mut self,
        operation: MysqlTableOperation,
        target: &MaintainedRelation,
        session_db: &str,
    ) -> Result<MysqlMaintenanceResult, EngineError> {
        let verb = operation.name();
        let name = &target.name;
        let db = match database_of(name) {
            Some(d) if !d.is_empty() => d,
            _ if is_qualified(name) => schema_of(name),
            _ => session_db,
        };
        let label = alloc::format!("{db}.{}", bare_of(name));
        let row = |kind: &str, text: &str| {
            Row::new(
                [label.as_str(), verb, kind, text]
                    .into_iter()
                    .map(|v| Value::text(String::from(v)))
                    .collect(),
            )
        };
        let tables = match self.maintained_tables(core::slice::from_ref(target), verb) {
            Ok(tables) => tables,
            Err(EngineError::Storage(StorageError::TableNotFound { .. })) => {
                let (message, kind, status) =
                    self.mysql_maintenance_missing(name, db, session_db, &label);
                return Ok(MysqlMaintenanceResult {
                    tables: Vec::new(),
                    rows: alloc::vec![row("Error", &message), row(kind, status)],
                });
            }
            Err(e) => return Err(e),
        };
        let rows = match operation {
            MysqlTableOperation::Check
                if tables
                    .iter()
                    .any(|(key, _)| !self.table_layout_is_consistent(key)) =>
            {
                alloc::vec![
                    row("Error", "Inconsistent table layout"),
                    row("error", "Corrupt")
                ]
            }
            MysqlTableOperation::Optimize => alloc::vec![
                row(
                    "note",
                    "Table does not support optimize, doing recreate + analyze instead"
                ),
                row("status", "OK"),
            ],
            _ => alloc::vec![row("status", "OK")],
        };
        Ok(MysqlMaintenanceResult { tables, rows })
    }

    fn mysql_maintenance_missing(
        &self,
        name: &str,
        db: &str,
        session_db: &str,
        label: &str,
    ) -> (String, &'static str, &'static str) {
        if db != session_db && !self.mysql_database_exists(db) {
            (
                alloc::format!("Unknown database '{db}'"),
                "error",
                "Corrupt",
            )
        } else if self.active_catalog().view(name).is_some() {
            (
                alloc::format!("'{label}' is not BASE TABLE"),
                "status",
                "Operation failed",
            )
        } else {
            (
                alloc::format!("Table '{label}' doesn't exist"),
                "status",
                "Operation failed",
            )
        }
    }

    fn table_layout_is_consistent(&self, key: &str) -> bool {
        self.active_catalog().get_by_key(key).is_some_and(|table| {
            let row_count = table.row_count();
            let width = table.schema().columns.len();
            table.headers().len() == row_count
                && table.rowids().len() == row_count
                && table.rows().iter().all(|row| row.values.len() == width)
        })
    }

    fn mysql_flush_tables(
        &mut self,
        targets: &[MaintainedRelation],
    ) -> Result<QueryResult, EngineError> {
        self.require_owner(None, || "FLUSH TABLES".into())?;
        self.maintained_tables(targets, "flush")?;
        // the catalog has no open-table cache to close
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }
}
