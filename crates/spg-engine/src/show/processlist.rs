//! MySQL's `SHOW PROCESSLIST` and `information_schema.PROCESSLIST`: the
//! live connections, read through the activity provider `spg_stat_activity`
//! uses. Measured against MariaDB 11: `Id` is the connection's own
//! `CONNECTION_ID()`, an idle connection reports Command `Sleep` with NULL
//! `Info`, and a busy one reports `Query` with the statement text.
//!
//! MySQL 9.7.4, measured: an account without the PROCESS privilege sees
//! only the threads of its own account, in both; with PROCESS it sees every
//! thread. PROCESS stands for what lets a role read every session's
//! statement in `pg_stat_activity`: a superuser, or the privileges of
//! `pg_read_all_stats` (`pg_monitor` is a member of it).

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, Row, Value};

use crate::{Engine, QueryResult};

impl Engine {
    /// `SHOW PROCESSLIST`. A host with no provider registered (the
    /// embedded path, which has exactly one logical connection and no
    /// registry) answers the single self row.
    pub(crate) fn exec_show_processlist(&self) -> QueryResult {
        let columns = alloc::vec![
            ColumnSchema::new("Id", DataType::Int, false),
            ColumnSchema::new("User", DataType::Text, false),
            ColumnSchema::new("Host", DataType::Text, false),
            ColumnSchema::new("db", DataType::Text, true),
            ColumnSchema::new("Command", DataType::Text, false),
            ColumnSchema::new("Time", DataType::Int, false),
            ColumnSchema::new("State", DataType::Text, true),
            ColumnSchema::new("Info", DataType::Text, true),
        ];
        let Some(provider) = self.activity_provider else {
            let rows = alloc::vec![Row::new(alloc::vec![
                Value::Int(1),
                Value::text("postgres"),
                Value::text("localhost"),
                Value::text("postgres"),
                Value::text::<String>("Query".into()),
                Value::Int(0),
                Value::text::<String>("executing".into()),
                Value::text::<String>("SHOW PROCESSLIST".into()),
            ])];
            return QueryResult::Rows { columns, rows };
        };
        let all = self.may_read_all_stats();
        let account = self.session_user();
        let rows: Vec<Row<'static>> = provider()
            .into_iter()
            .filter(|r| all || r.user == account)
            .map(|r| {
                let idle = r.current_sql.is_empty();
                Row::new(alloc::vec![
                    Value::Int(i32::try_from(r.pid).unwrap_or(i32::MAX)),
                    Value::text(r.user),
                    // `addr:port` for a TCP client, `localhost` for a unix socket
                    if r.client_addr.is_empty() {
                        Value::text("localhost")
                    } else {
                        Value::text(alloc::format!("{}:{}", r.client_addr, r.client_port))
                    },
                    // the database that connection selected, NULL when none
                    if r.database.is_empty() {
                        Value::Null
                    } else {
                        Value::text(r.database)
                    },
                    Value::text(if idle { "Sleep" } else { "Query" }),
                    Value::Int(i32::try_from(r.elapsed_us / 1_000_000).unwrap_or(i32::MAX)),
                    if r.wait_event.is_empty() {
                        Value::Null
                    } else {
                        Value::text(r.wait_event)
                    },
                    if idle {
                        Value::Null
                    } else {
                        Value::text(r.current_sql)
                    },
                ])
            })
            .collect();
        QueryResult::Rows { columns, rows }
    }

    /// `information_schema.PROCESSLIST`: the same rows under MySQL's upper
    /// case column names.
    pub(crate) fn exec_info_processlist(&self) -> QueryResult {
        let mut answer = self.exec_show_processlist();
        if let QueryResult::Rows { columns, .. } = &mut answer {
            for c in columns {
                c.name.make_ascii_uppercase();
            }
        }
        answer
    }
}
