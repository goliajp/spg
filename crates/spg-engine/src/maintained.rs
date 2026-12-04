//! The relations a VACUUM or ANALYZE names, resolved as PostgreSQL 18.6
//! resolves them: every name before any work, so a missing one is the
//! error and nothing has been done; then each one's column list when it
//! is analysed, so the tables before a bad list are analysed already.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::MaintainedRelation;
use spg_sql::namespace::{bare_of, database_of, is_qualified, schema_of};
use spg_storage::{ColumnSchema, DataType, Row, StorageError, Value};

use crate::{Engine, EngineError, QueryResult};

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

    /// MySQL 9.7.4's `ANALYZE TABLE`: a result set with one verdict per
    /// written name, labelled `db.name` as written, the session's database
    /// for a bare one. A missing table, a view or an unknown database is a
    /// verdict row, not an error, and the other names are analysed.
    pub(crate) fn mysql_analyze(
        &mut self,
        targets: &[MaintainedRelation],
    ) -> Result<QueryResult, EngineError> {
        let session_db = String::from(self.session_param("spg.database").unwrap_or("spg"));
        let mut tables = Vec::new();
        let mut rows = Vec::new();
        for r in targets {
            // a written `db.t` reaches here keyed `db<NUL>public<NUL>t`
            let db = match database_of(&r.name) {
                Some(d) if !d.is_empty() => d,
                _ if is_qualified(&r.name) => schema_of(&r.name),
                _ => &session_db,
            };
            let label = alloc::format!("{db}.{}", bare_of(&r.name));
            let verdict = match self.maintained_tables(core::slice::from_ref(r), "analyze") {
                Ok(found) => {
                    tables.extend(found);
                    None
                }
                Err(EngineError::Storage(StorageError::TableNotFound { .. })) => {
                    Some(if db != session_db && !self.mysql_database_exists(db) {
                        (
                            alloc::format!("Unknown database '{db}'"),
                            "error",
                            "Corrupt",
                        )
                    } else if self.active_catalog().view(&r.name).is_some() {
                        let text = alloc::format!("'{label}' is not BASE TABLE");
                        (text, "status", "Operation failed")
                    } else {
                        let text = alloc::format!("Table '{label}' doesn't exist");
                        (text, "status", "Operation failed")
                    })
                }
                Err(e) => return Err(e),
            };
            let row = |kind: &str, text: &str| {
                let cells = [label.as_str(), "analyze", kind, text];
                Row::new(
                    cells
                        .iter()
                        .map(|c| Value::text(String::from(*c)))
                        .collect(),
                )
            };
            match verdict {
                None => rows.push(row("status", "OK")),
                Some((error, kind, text)) => {
                    rows.push(row("Error", &error));
                    rows.push(row(kind, text));
                }
            }
        }
        self.analyze_tables(&tables, false)?;
        let columns = ["Table", "Op", "Msg_type", "Msg_text"]
            .iter()
            .map(|n| ColumnSchema::new(*n, DataType::Text, false))
            .collect();
        Ok(QueryResult::Rows { columns, rows })
    }
}
