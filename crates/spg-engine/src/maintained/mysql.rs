//! MySQL's `ANALYZE`, `CHECK`, `OPTIMIZE` and `REPAIR TABLE`: a result set
//! with a verdict per written name, in MySQL 9.7.4's words. ANALYZE takes
//! statistics, OPTIMIZE frees dead rows and does too, CHECK compares the
//! table's rows with its layout whatever its options ask, and REPAIR does
//! nothing, as it does nothing to an InnoDB table.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{MaintainedRelation, MysqlTableOperation};
use spg_sql::namespace::{bare_of, database_of, is_qualified, schema_of};
use spg_storage::{ColumnSchema, DataType, MysqlOrigin, ResultKind, Row, RowLocator, Value};

use crate::{Engine, EngineError, QueryResult};

pub(super) const INFORMATION_SCHEMA: &str = "information_schema";

/// A written name: `db.table` as the answer shows it, and what it is.
pub(super) struct MysqlTarget {
    pub(super) label: String,
    pub(super) kind: TargetKind,
}

pub(super) enum TargetKind {
    /// Its key, a partitioned table's partitions' before it.
    Table(Vec<String>),
    View,
    System,
    Missing,
    NoDatabase,
}

impl MysqlTarget {
    /// Why it is not a base table.
    pub(super) fn refusal(&self) -> String {
        let label = &self.label;
        match self.kind {
            TargetKind::Missing => alloc::format!("Table '{label}' doesn't exist"),
            TargetKind::NoDatabase => {
                let db = label.split('.').next().unwrap_or(label);
                alloc::format!("Unknown database '{db}'")
            }
            _ => alloc::format!("'{label}' is not BASE TABLE"),
        }
    }
}

/// A string column of these answers, of MySQL type `ty` and length `len`.
pub(super) fn text_column(name: &str, ty: u8, len: u32) -> ColumnSchema {
    let mut col = ColumnSchema::new(name, DataType::Text, true);
    col.result_kind = ResultKind::MysqlString(ty);
    col.mysql_len = Some(len);
    col.mysql_origin = Some(alloc::boxed::Box::new(MysqlOrigin::default()));
    col
}

impl Engine {
    pub(super) fn mysql_target(&self, name: &str) -> MysqlTarget {
        let session_db = self.session_param("spg.database").unwrap_or("spg");
        let db = match database_of(name) {
            Some(d) if !d.is_empty() => d,
            _ if is_qualified(name) => schema_of(name),
            _ => session_db,
        };
        let cat = self.active_catalog();
        let mut label = alloc::format!("{db}.{}", bare_of(name));
        let kind = if db.eq_ignore_ascii_case(INFORMATION_SCHEMA) {
            label = alloc::format!("{INFORMATION_SCHEMA}.{}", bare_of(name).to_uppercase());
            if self.names_system_view(name) {
                TargetKind::System
            } else {
                TargetKind::Missing
            }
        } else if let Some(t) = cat.get(name) {
            let key = t.schema().name.clone();
            TargetKind::Table(crate::rel_estimates::partitions_first(cat, key))
        } else if db != session_db && !self.mysql_database_exists(db) {
            TargetKind::NoDatabase
        } else if cat.view(name).is_some() {
            TargetKind::View
        } else {
            TargetKind::Missing
        };
        MysqlTarget { label, kind }
    }

    /// Whether `name` is a view of `information_schema`.
    fn names_system_view(&self, name: &str) -> bool {
        let bare = bare_of(name).to_ascii_lowercase();
        let key = alloc::format!("{INFORMATION_SCHEMA}{}{bare}", spg_sql::namespace::SEP);
        self.system_relation(&key).is_some()
    }

    /// One verdict per written name; the work follows every verdict.
    pub(crate) fn mysql_maintain(
        &mut self,
        operation: MysqlTableOperation,
        targets: &[MaintainedRelation],
    ) -> Result<QueryResult, EngineError> {
        use MysqlTableOperation::{Analyze, Flush, Optimize};
        if operation == Flush {
            return self.mysql_flush_tables(targets);
        }
        let mut tables = Vec::new();
        let mut rows = Vec::new();
        for target in targets {
            let found = self.mysql_target(&target.name);
            let verdict = self.mysql_verdict(operation, &target.name, &found)?;
            rows.extend(verdict.into_iter().map(|(kind, text)| {
                let row = [
                    found.label.clone(),
                    operation.name().into(),
                    kind.into(),
                    text,
                ];
                Row::new(row.into_iter().map(Value::text).collect())
            }));
            let works = matches!(operation, Analyze | Optimize);
            if works
                && let TargetKind::Table(keys) = &found.kind
                && self
                    .mysql_unlocked(&target.name, operation == Optimize)
                    .is_none()
            {
                // the account's SELECT and INSERT are what MySQL asks for, not
                // PostgreSQL's MAINTAIN
                tables.extend(keys.iter().map(|k| (k.clone(), target.columns.clone())));
            }
        }
        if operation == Optimize {
            for (key, _) in &tables {
                self.vacuum_one_table(key);
            }
        }
        if !tables.is_empty() {
            self.analyze_tables(&tables, false)?;
        }
        let columns = alloc::vec![
            text_column("Table", 0xfd, 512),
            text_column("Op", 0xfd, 40),
            text_column("Msg_type", 0xfd, 40),
            text_column("Msg_text", 0xfa, 0x18_0000),
        ];
        Ok(QueryResult::Rows { columns, rows })
    }

    /// The type and text of each message about one written name.
    fn mysql_verdict(
        &self,
        operation: MysqlTableOperation,
        name: &str,
        target: &MysqlTarget,
    ) -> Result<Vec<(&'static str, String)>, EngineError> {
        use MysqlTableOperation::{Check, Optimize, Repair};
        let failed = |message: String| {
            alloc::vec![("Error", message), ("status", "Operation failed".into())]
        };
        let corrupt =
            |message: String| alloc::vec![("Error", message), ("error", "Corrupt".into())];
        let ok = ("status", String::from("OK"));
        if let Some(message) = self.mysql_unlocked(name, matches!(operation, Optimize | Repair)) {
            return Ok(failed(message));
        }
        Ok(match (&target.kind, operation) {
            (TargetKind::Table(_), Repair) => alloc::vec![(
                "note",
                "The storage engine for the table doesn't support repair".into()
            )],
            (TargetKind::Table(_), Optimize) => alloc::vec![
                (
                    "note",
                    "Table does not support optimize, doing recreate + analyze instead".into()
                ),
                ok,
            ],
            (TargetKind::Table(keys), Check)
                if !keys.iter().all(|key| self.table_layout_is_consistent(key)) =>
            {
                corrupt("Inconsistent table layout".into())
            }
            (TargetKind::Table(keys), Check)
                if let unread = self.unreadable_frozen_rows(keys)
                    && unread != 0 =>
            {
                corrupt(alloc::format!("{unread} frozen rows cannot be read"))
            }
            (TargetKind::View, Check) => match self.refuse_write_through_invalid_view(name) {
                Err(EngineError::Unsupported(message)) => corrupt(message),
                other => other.map(|()| alloc::vec![ok])?,
            },
            (TargetKind::Table(_), _) | (TargetKind::System, Check) => alloc::vec![ok],
            (TargetKind::NoDatabase, _) => corrupt(target.refusal()),
            _ => failed(target.refusal()),
        })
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

    /// How many rows a freeze moved out of the tables `keys` name no
    /// segment gives back, which every read leaves out.
    fn unreadable_frozen_rows(&self, keys: &[String]) -> usize {
        let cat = self.active_catalog();
        let tables = keys.iter().filter_map(|key| cat.get_by_key(key));
        let mut unread = 0;
        for table in tables.filter(|t| t.has_cold_rows_fast()) {
            let key = &table.schema().name;
            for (row, at) in table.cold_capable_indices().flat_map(|i| i.iter_asc()) {
                for locator in at {
                    if let RowLocator::Cold { segment_id, .. } = locator
                        && cat.resolve_cold_locator(key, *segment_id, row).is_none()
                    {
                        unread += 1;
                    }
                }
            }
        }
        unread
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
