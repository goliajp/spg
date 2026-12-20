//! MySQL's `ANALYZE`, `CHECK`, `OPTIMIZE` and `REPAIR TABLE`: a result set
//! with a verdict per written name, in MySQL 9.7.4's words. ANALYZE takes
//! statistics, OPTIMIZE frees dead rows and does too, CHECK compares the
//! table's rows with its layout whatever its options ask, next to other
//! connections' statements, and REPAIR does nothing, as it does nothing to
//! an InnoDB table.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{MaintainedRelation, MysqlTableOperation};
use spg_sql::namespace::{bare_of, database_of, is_qualified, schema_of};
use spg_storage::{ColumnSchema, DataType, MysqlOrigin, ResultKind, Row, Value};

use crate::{CancelToken, Engine, EngineError, QueryResult};

mod check;

/// The type and text of each message about one written name.
type Verdict = Vec<(&'static str, String)>;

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

fn ok() -> Verdict {
    alloc::vec![("status", "OK".into())]
}

fn failed(message: String) -> Verdict {
    alloc::vec![("Error", message), ("status", "Operation failed".into())]
}

fn corrupt(message: String) -> Verdict {
    alloc::vec![("Error", message), ("error", "Corrupt".into())]
}

/// Adds a row to `rows` for each message about the name shown as `label`.
fn tell(
    rows: &mut Vec<Row<'static>>,
    label: &str,
    operation: MysqlTableOperation,
    verdict: Verdict,
) {
    rows.extend(verdict.into_iter().map(|(kind, text)| {
        let row = [label.into(), operation.name().into(), kind.into(), text];
        Row::new(row.into_iter().map(Value::text).collect())
    }));
}

fn answer(rows: Vec<Row<'static>>) -> QueryResult {
    let columns = alloc::vec![
        text_column("Table", 0xfd, 512),
        text_column("Op", 0xfd, 40),
        text_column("Msg_type", 0xfd, 40),
        text_column("Msg_text", 0xfa, 0x18_0000),
    ];
    QueryResult::Rows { columns, rows }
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
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        use MysqlTableOperation::{Analyze, Check, Flush, Optimize};
        match operation {
            Flush => return self.mysql_flush_tables(targets),
            Check => return self.mysql_check(targets, cancel),
            _ => {}
        }
        let mut tables = Vec::new();
        let mut rows = Vec::new();
        for target in targets {
            let found = self.mysql_target(&target.name);
            let verdict = self.mysql_verdict(operation, &target.name, &found);
            tell(&mut rows, &found.label, operation, verdict);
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
        Ok(answer(rows))
    }

    fn mysql_verdict(
        &self,
        operation: MysqlTableOperation,
        name: &str,
        target: &MysqlTarget,
    ) -> Verdict {
        use MysqlTableOperation::{Optimize, Repair};
        if let Some(message) = self.mysql_unlocked(name, matches!(operation, Optimize | Repair)) {
            return failed(message);
        }
        match (&target.kind, operation) {
            (TargetKind::Table(_), Repair) => alloc::vec![(
                "note",
                "The storage engine for the table doesn't support repair".into()
            )],
            (TargetKind::Table(_), Optimize) => alloc::vec![
                (
                    "note",
                    "Table does not support optimize, doing recreate + analyze instead".into()
                ),
                ("status", "OK".into()),
            ],
            (TargetKind::Table(_), _) => ok(),
            (TargetKind::NoDatabase, _) => corrupt(target.refusal()),
            _ => failed(target.refusal()),
        }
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
