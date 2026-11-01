//! The column shapes of the activity and lock views, which their rows
//! and `pg_attribute` both read.

use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType};

/// 9.0.0 (N19) — `pg_locks`'s shape, so the catalog can list its
/// columns without running the view. It was a static vec inside
/// `exec_pg_locks`, which is why `pg_locks` answered a query and had
/// no `pg_attribute` rows.
pub(crate) fn pg_locks_schema() -> Vec<ColumnSchema> {
    // 9.2.0 — PostgreSQL 18's sixteen columns, in its order and with its
    // types. There were nine, `database` and `relation` were names, and
    // `waitstart` was `waitstart_us`: a monitor comparing `relation` with
    // `'t'::regclass`, or joining it to `pg_class.oid`, failed.
    alloc::vec![
        ColumnSchema::new("locktype", DataType::Text, false),
        ColumnSchema::new("database", DataType::Oid, true),
        ColumnSchema::new("relation", DataType::Oid, true),
        ColumnSchema::new("page", DataType::Int, true),
        ColumnSchema::new("tuple", DataType::SmallInt, true),
        ColumnSchema::new("virtualxid", DataType::Text, true),
        ColumnSchema::new("transactionid", DataType::Xid, true),
        ColumnSchema::new("classid", DataType::Oid, true),
        ColumnSchema::new("objid", DataType::Oid, true),
        ColumnSchema::new("objsubid", DataType::SmallInt, true),
        ColumnSchema::new("virtualtransaction", DataType::Text, false),
        ColumnSchema::new("pid", DataType::Int, false),
        ColumnSchema::new("mode", DataType::Text, false),
        ColumnSchema::new("granted", DataType::Bool, false),
        ColumnSchema::new("fastpath", DataType::Bool, false),
        // Nullable: a granted lock never waited.
        ColumnSchema::new("waitstart", DataType::Timestamptz, true),
    ]
}

/// 9.0.0 (N19) — the shape alone, so the catalog can list this
/// relation's columns without running the view.
pub(crate) fn pg_stat_activity_schema() -> Vec<ColumnSchema> {
    alloc::vec![
        ColumnSchema::new("datid", DataType::Oid, true),
        ColumnSchema::new("datname", DataType::Name, true),
        ColumnSchema::new("pid", DataType::Int, false),
        ColumnSchema::new("leader_pid", DataType::Int, true),
        ColumnSchema::new("usesysid", DataType::Oid, true),
        ColumnSchema::new("usename", DataType::Name, true),
        ColumnSchema::new("application_name", DataType::Text, false),
        ColumnSchema::new("client_addr", DataType::Inet, true),
        ColumnSchema::new("client_hostname", DataType::Text, true),
        ColumnSchema::new("client_port", DataType::Int, true),
        ColumnSchema::new("backend_start", DataType::Timestamptz, true),
        ColumnSchema::new("xact_start", DataType::Timestamptz, true),
        ColumnSchema::new("query_start", DataType::Timestamptz, true),
        ColumnSchema::new("state_change", DataType::Timestamptz, true),
        ColumnSchema::new("wait_event_type", DataType::Text, true),
        ColumnSchema::new("wait_event", DataType::Text, true),
        ColumnSchema::new("state", DataType::Text, true),
        ColumnSchema::new("backend_xid", DataType::Xid, true),
        ColumnSchema::new("backend_xmin", DataType::Xid, true),
        ColumnSchema::new("query_id", DataType::BigInt, true),
        ColumnSchema::new("query", DataType::Text, false),
        ColumnSchema::new("backend_type", DataType::Text, false),
    ]
}

/// 9.0.0 (N19) — the shape alone, so the catalog can list this
/// relation's columns without running the view.
pub(crate) fn pg_statio_user_tables_schema() -> Vec<ColumnSchema> {
    alloc::vec![
        ColumnSchema::new("relid", DataType::Oid, false),
        ColumnSchema::new("schemaname", DataType::Name, false),
        ColumnSchema::new("relname", DataType::Name, false),
        ColumnSchema::new("heap_blks_read", DataType::BigInt, false),
        ColumnSchema::new("heap_blks_hit", DataType::BigInt, false),
        ColumnSchema::new("idx_blks_read", DataType::BigInt, false),
        ColumnSchema::new("idx_blks_hit", DataType::BigInt, false),
        ColumnSchema::new("toast_blks_read", DataType::BigInt, false),
        ColumnSchema::new("toast_blks_hit", DataType::BigInt, false),
        ColumnSchema::new("tidx_blks_read", DataType::BigInt, false),
        ColumnSchema::new("tidx_blks_hit", DataType::BigInt, false),
    ]
}
