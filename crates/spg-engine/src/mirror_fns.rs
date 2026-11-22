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
            "pg_cursor"
            | "pg_get_loaded_modules"
            | "pg_available_wal_summaries"
            | "pg_ls_summariesdir" => Vec::new(),
            _ => return None,
        })
    }
}
