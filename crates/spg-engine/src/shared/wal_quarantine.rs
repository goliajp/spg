//! What crash recovery skipped. A statement, or a transaction's rows,
//! that the engine refuses when the WAL is replayed is quarantined: left
//! out, while the start goes on. Each one is kept here so that
//! `spg_wal_quarantine` can list it; a start with none lists no rows.
//!
//! In memory only, for the recovery this process ran: a record the WAL
//! still holds is quarantined again by the next start that replays it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, Row, Value};

use crate::{Engine, QueryResult};

/// One quarantined record of the WAL.
#[derive(Debug, Clone)]
pub(crate) struct Quarantined {
    /// The WAL file it was read from; `None` when the reader did not say.
    wal_file: Option<String>,
    /// Where its frame starts in that file.
    wal_offset: u64,
    /// `statement` or `transaction`.
    kind: &'static str,
    /// The statement's text; `None` for a transaction's rows, which the
    /// WAL holds as row images, not SQL.
    statement: Option<String>,
    /// Why the engine refused it.
    error: String,
}

impl Engine {
    /// Note that recovery skipped one statement the engine refused.
    pub fn note_quarantined_statement(
        &self,
        wal_file: Option<&str>,
        wal_offset: u64,
        statement: &str,
        error: &str,
    ) {
        self.note_quarantined(wal_file, wal_offset, "statement", Some(statement), error);
    }

    /// Note that recovery rolled back and skipped a transaction whose
    /// rows did not apply.
    pub fn note_quarantined_transaction(
        &self,
        wal_file: Option<&str>,
        wal_offset: u64,
        error: &str,
    ) {
        self.note_quarantined(wal_file, wal_offset, "transaction", None, error);
    }

    fn note_quarantined(
        &self,
        wal_file: Option<&str>,
        wal_offset: u64,
        kind: &'static str,
        statement: Option<&str>,
        error: &str,
    ) {
        self.shared.wal_quarantine.lock().push(Quarantined {
            wal_file: wal_file.map(String::from),
            wal_offset,
            kind,
            statement: statement.map(String::from),
            error: String::from(error),
        });
    }

    /// How many records recovery quarantined in this process.
    #[must_use]
    pub fn wal_quarantine_count(&self) -> usize {
        self.shared.wal_quarantine.lock().len()
    }

    /// `spg_wal_quarantine`: one row per quarantined record, in the order
    /// recovery met them. A role that may not read all statistics sees the
    /// rows with `statement` and `error` hidden, as `pg_stat_activity` hides
    /// another role's query.
    pub(crate) fn exec_spg_wal_quarantine(&self) -> QueryResult {
        let columns = alloc::vec![
            ColumnSchema::new("seq", DataType::BigInt, false),
            ColumnSchema::new("wal_file", DataType::Text, true),
            ColumnSchema::new("wal_offset", DataType::BigInt, false),
            ColumnSchema::new("kind", DataType::Text, false),
            ColumnSchema::new("statement", DataType::Text, true),
            ColumnSchema::new("error", DataType::Text, false),
        ];
        let held = self.shared.wal_quarantine.lock().clone();
        let shown = self.may_read_all_stats();
        let hidden = || Value::text(String::from("<insufficient privilege>"));
        let rows: Vec<Row<'static>> = held
            .into_iter()
            .zip(1i64..)
            .map(|(q, seq)| {
                Row::new(alloc::vec![
                    Value::BigInt(seq),
                    q.wal_file.map_or(Value::Null, Value::text),
                    Value::BigInt(i64::try_from(q.wal_offset).unwrap_or(i64::MAX)),
                    Value::text(String::from(q.kind)),
                    match q.statement {
                        Some(_) if !shown => hidden(),
                        s => s.map_or(Value::Null, Value::text),
                    },
                    if shown {
                        Value::text(q.error)
                    } else {
                        hidden()
                    },
                ])
            })
            .collect();
        QueryResult::Rows { columns, rows }
    }
}
