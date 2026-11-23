//! Set-returning built-ins behind PostgreSQL 18.6's system views, called
//! by their own names: `pg_get_wait_events()`, `pg_prepared_statement()`,
//! `pg_get_wal_resource_managers()`, and those that list nothing here, as
//! they do on a server that has no open cursor, loaded module or WAL
//! summary.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, Row, Value};

use crate::Engine;

/// PostgreSQL's built-in WAL resource managers, by id.
const RESOURCE_MANAGERS: [&str; 22] = [
    "XLOG",
    "Transaction",
    "Storage",
    "CLOG",
    "Database",
    "Tablespace",
    "MultiXact",
    "RelMap",
    "Standby",
    "Heap2",
    "Heap",
    "Btree",
    "Hash",
    "Gin",
    "Gist",
    "Sequence",
    "SPGist",
    "BRIN",
    "CommitTs",
    "ReplicationOrigin",
    "Generic",
    "LogicalMessage",
];

/// `name`'s columns, or `None` for another function.
pub(crate) fn columns(name: &str) -> Option<Vec<ColumnSchema>> {
    use DataType::{BigInt, Bool, Int, PgLsn, Text, Timestamptz};
    let col = |n: &str, ty: DataType| ColumnSchema::new(n, ty, true);
    Some(match name {
        "ts_stat" => crate::ts_stat::columns(),
        "pg_prepared_xact" => alloc::vec![
            col("transaction", DataType::Xid),
            col("gid", Text),
            col("prepared", Timestamptz),
            col("ownerid", DataType::Oid),
            col("dbid", DataType::Oid),
        ],
        "pg_get_aios" => [
            ("pid", Int),
            ("io_id", Int),
            ("io_generation", BigInt),
            ("state", Text),
            ("operation", Text),
            ("off", BigInt),
            ("length", BigInt),
            ("target", Text),
            ("handle_data_len", DataType::SmallInt),
            ("raw_result", Int),
            ("result", Text),
            ("target_desc", Text),
            ("f_sync", Bool),
            ("f_localmem", Bool),
            ("f_buffered", Bool),
        ]
        .into_iter()
        .map(|(n, t)| col(n, t))
        .collect(),
        "pg_get_catalog_foreign_keys" => alloc::vec![
            col("fktable", DataType::RegClass),
            col("fkcols", DataType::TextArray),
            col("pktable", DataType::RegClass),
            col("pkcols", DataType::TextArray),
            col("is_array", Bool),
            col("is_opt", Bool),
        ],
        "pg_timezone_abbrevs_zone" | "pg_timezone_abbrevs_abbrevs" => {
            crate::system_catalog::pg_timezone_abbrevs_schema()
        }
        // the view's columns but its joined `database`
        "pg_get_replication_slots" => {
            let mut cols = crate::system_catalog::monitoring_views::pg_replication_slots_schema();
            cols.retain(|c| c.name != "database");
            cols
        }
        "pg_cursor" => alloc::vec![
            col("name", Text),
            col("statement", Text),
            col("is_holdable", Bool),
            col("is_binary", Bool),
            col("is_scrollable", Bool),
            col("creation_time", Timestamptz),
        ],
        "pg_prepared_statement" => crate::system_catalog::pg_prepared_statements_schema(),
        "pg_get_wait_events" => {
            alloc::vec![
                col("type", Text),
                col("name", Text),
                col("description", Text)
            ]
        }
        "pg_get_wal_resource_managers" => {
            alloc::vec![
                col("rm_id", Int),
                col("rm_name", Text),
                col("rm_builtin", Bool)
            ]
        }
        "pg_get_loaded_modules" => {
            alloc::vec![
                col("module_name", Text),
                col("version", Text),
                col("file_name", Text)
            ]
        }
        "pg_available_wal_summaries" => {
            alloc::vec![
                col("tli", BigInt),
                col("start_lsn", PgLsn),
                col("end_lsn", PgLsn)
            ]
        }
        "pg_ls_summariesdir" => alloc::vec![
            col("name", Text),
            col("size", BigInt),
            col("modification", Timestamptz),
        ],
        _ => return None,
    })
}

impl Engine {
    /// `name`'s rows, or `None` for another function.
    pub(crate) fn mirror_fn_rows(&self, name: &str) -> Option<Vec<Row<'static>>> {
        Some(match name {
            "pg_timezone_abbrevs_zone" | "pg_timezone_abbrevs_abbrevs" => {
                let now = self.clock.map_or(0, |f| f());
                let session = self
                    .sess()
                    .session_params
                    .get("timezone")
                    .map(String::as_str);
                let zone = name == "pg_timezone_abbrevs_zone";
                crate::tz_abbrevs::part_rows(now, session, !zone, zone)
            }
            "pg_get_replication_slots" => {
                let (cols, mut rows) =
                    crate::system_catalog::monitoring_views::synth_pg_replication_slots(self);
                let at = cols.iter().position(|c| c.name == "database")?;
                rows.iter_mut().for_each(|r| _ = r.values.remove(at));
                rows
            }
            "pg_prepared_statement" => {
                crate::system_catalog::synth_pg_prepared_statements(
                    &self.sess().prepared_statements,
                )
                .1
            }
            "pg_get_wait_events" => crate::catalog_views::wait_events::events()
                .map(|(t, n, d)| {
                    Row::new(alloc::vec![Value::text(t), Value::text(n), Value::text(d)])
                })
                .collect(),
            "pg_get_wal_resource_managers" => (0..)
                .zip(RESOURCE_MANAGERS)
                .map(|(id, name)| {
                    Row::new(alloc::vec![
                        Value::Int(id),
                        Value::text(name),
                        Value::Bool(true)
                    ])
                })
                .collect(),
            "pg_get_catalog_foreign_keys" => crate::catalog_fkeys::KEYS
                .iter()
                .map(|&(fo, f, fc, po, p, pc, array, opt)| {
                    let cols = |s: &str| {
                        Value::TextArray(s.split(' ').map(|c| Some(String::from(c))).collect())
                    };
                    Row::new(alloc::vec![
                        Value::RegClass(fo, f.into()),
                        cols(fc),
                        Value::RegClass(po, p.into()),
                        cols(pc),
                        Value::Bool(array),
                        Value::Bool(opt),
                    ])
                })
                .collect(),
            "pg_cursor" => self.pg_cursor_rows(),
            "pg_prepared_xact"
            | "pg_get_aios"
            | "pg_get_loaded_modules"
            | "pg_available_wal_summaries"
            | "pg_ls_summariesdir" => Vec::new(),
            _ => return None,
        })
    }
}

/// The refusal PostgreSQL gives `name` here: NUMA it was not built for,
/// a WAL summary that was never written. `None` for another function.
pub(crate) fn refusal(
    name: &str,
    args: &[spg_sql::ast::Expr],
    ctx: &crate::eval::EvalContext<'_>,
) -> Option<crate::EngineError> {
    let raised = |code: &'static str, message: String| crate::EngineError::Raised {
        sqlstate: alloc::borrow::Cow::Borrowed(code),
        message,
    };
    match name {
        "pg_get_shmem_allocations_numa" => Some(raised(
            "XX000",
            String::from("libnuma initialization failed or NUMA is not supported on this platform"),
        )),
        "pg_wal_summary_contents" => {
            let row = Row::new(Vec::new());
            let n = |i: usize| match args.get(i).map(|e| crate::eval::eval_expr(e, &row, ctx)) {
                Some(Ok(Value::BigInt(n))) => u64::try_from(n).ok(),
                Some(Ok(Value::Int(n))) => u64::try_from(n).ok(),
                Some(Ok(v @ (Value::Text(_) | Value::PgLsn(_)))) => crate::wal_names::lsn_of(&v),
                _ => None,
            };
            let (Some(tli), Some(start), Some(end)) = (n(0), n(1), n(2)) else {
                return None;
            };
            Some(raised(
                "58P01",
                alloc::format!(
                    "could not open file \"pg_wal/summaries/{tli:08X}{start:016X}{end:016X}.summary\": No such file or directory"
                ),
            ))
        }
        _ => None,
    }
}
