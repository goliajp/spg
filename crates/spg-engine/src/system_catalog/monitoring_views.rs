//! The monitoring views SPG has no activity for, in PostgreSQL 18.6's
//! columns: the vacuum and analyze progress views and `pg_stat_replication`
//! are empty, `pg_stat_bgwriter` and `pg_stat_io` hold one row of zeros,
//! and `pg_replication_slots` lists the slots the catalog records. Each
//! view's columns come from one function its rows and `pg_attribute` share.

use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType, NumericKind, Row, Value};

use crate::Engine;

fn columns(cols: &[(&str, DataType, bool)]) -> Vec<ColumnSchema> {
    cols.iter()
        .map(|(name, ty, nullable)| ColumnSchema::new(*name, *ty, *nullable))
        .collect()
}

const NUMERIC: DataType = DataType::Numeric {
    precision: 0,
    scale: 0,
};

fn numeric_zero() -> Value<'static> {
    Value::Numeric {
        scaled: 0,
        scale: 0,
        kind: NumericKind::Finite,
    }
}

const PROGRESS_HEAD: [(&str, DataType, bool); 5] = [
    ("pid", DataType::Int, false),
    ("datid", DataType::Oid, false),
    ("datname", DataType::Name, false),
    ("relid", DataType::Oid, false),
    ("phase", DataType::Text, false),
];

pub(crate) fn pg_stat_progress_vacuum_schema() -> Vec<ColumnSchema> {
    let mut cols = columns(&PROGRESS_HEAD);
    cols.extend(columns(&[
        ("heap_blks_total", DataType::BigInt, false),
        ("heap_blks_scanned", DataType::BigInt, false),
        ("heap_blks_vacuumed", DataType::BigInt, false),
        ("index_vacuum_count", DataType::BigInt, false),
        ("max_dead_tuple_bytes", DataType::BigInt, false),
        ("dead_tuple_bytes", DataType::BigInt, false),
        ("num_dead_item_ids", DataType::BigInt, false),
        ("indexes_total", DataType::BigInt, false),
        ("indexes_processed", DataType::BigInt, false),
        ("delay_time", DataType::Float, false),
    ]));
    cols
}

pub(crate) fn synth_pg_stat_progress_vacuum(
    _cat: &Catalog,
) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    (pg_stat_progress_vacuum_schema(), Vec::new())
}

pub(crate) fn pg_stat_progress_analyze_schema() -> Vec<ColumnSchema> {
    let mut cols = columns(&PROGRESS_HEAD);
    cols.extend(columns(&[
        ("sample_blks_total", DataType::BigInt, false),
        ("sample_blks_scanned", DataType::BigInt, false),
        ("ext_stats_total", DataType::BigInt, false),
        ("ext_stats_computed", DataType::BigInt, false),
        ("child_tables_total", DataType::BigInt, false),
        ("child_tables_done", DataType::BigInt, false),
        ("current_child_table_relid", DataType::Oid, false),
        ("delay_time", DataType::Float, false),
    ]));
    cols
}

pub(crate) fn synth_pg_stat_progress_analyze(
    _cat: &Catalog,
) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    (pg_stat_progress_analyze_schema(), Vec::new())
}

/// The buffer counters PostgreSQL 17 left here; the checkpoint ones moved
/// to `pg_stat_checkpointer`.
pub(crate) fn pg_stat_bgwriter_schema() -> Vec<ColumnSchema> {
    columns(&[
        ("buffers_clean", DataType::BigInt, false),
        ("maxwritten_clean", DataType::BigInt, false),
        ("buffers_alloc", DataType::BigInt, false),
        ("stats_reset", DataType::Timestamptz, true),
    ])
}

pub(crate) fn synth_pg_stat_bgwriter(_cat: &Catalog) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let zero = Value::BigInt(0);
    let row = Row::new(alloc::vec![zero.clone(), zero.clone(), zero, Value::Null]);
    (pg_stat_bgwriter_schema(), alloc::vec![row])
}

pub(crate) fn pg_stat_io_schema() -> Vec<ColumnSchema> {
    columns(&[
        ("backend_type", DataType::Text, false),
        ("object", DataType::Text, false),
        ("context", DataType::Text, false),
        ("reads", DataType::BigInt, false),
        ("read_bytes", NUMERIC, false),
        ("read_time", DataType::Float, false),
        ("writes", DataType::BigInt, false),
        ("write_bytes", NUMERIC, false),
        ("write_time", DataType::Float, false),
        ("writebacks", DataType::BigInt, false),
        ("writeback_time", DataType::Float, false),
        ("extends", DataType::BigInt, false),
        ("extend_bytes", NUMERIC, false),
        ("extend_time", DataType::Float, false),
        ("hits", DataType::BigInt, false),
        ("evictions", DataType::BigInt, false),
        ("reuses", DataType::BigInt, false),
        ("fsyncs", DataType::BigInt, false),
        ("fsync_time", DataType::Float, false),
        ("stats_reset", DataType::Timestamptz, true),
    ])
}

/// One row of zeros, so a dashboard's `sum(reads)` answers 0, not NULL.
pub(crate) fn synth_pg_stat_io(_cat: &Catalog) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = pg_stat_io_schema();
    let row = (schema.iter())
        .map(|c| match (c.name.as_str(), c.ty) {
            ("backend_type", _) => Value::text("client backend"),
            ("object", _) => Value::text("relation"),
            ("context", _) => Value::text("normal"),
            ("stats_reset", _) => Value::Null,
            (_, DataType::Float) => Value::Float(0.0),
            (_, DataType::Numeric { .. }) => numeric_zero(),
            _ => Value::BigInt(0),
        })
        .collect();
    (schema, alloc::vec![Row::new(row)])
}

pub(crate) fn pg_stat_replication_schema() -> Vec<ColumnSchema> {
    columns(&[
        ("pid", DataType::Int, false),
        ("usesysid", DataType::Oid, true),
        ("usename", DataType::Name, true),
        ("application_name", DataType::Text, true),
        ("client_addr", DataType::Inet, true),
        ("client_hostname", DataType::Text, true),
        ("client_port", DataType::Int, true),
        ("backend_start", DataType::Timestamptz, true),
        ("backend_xmin", DataType::Xid, true),
        ("state", DataType::Text, false),
        ("sent_lsn", DataType::PgLsn, true),
        ("write_lsn", DataType::PgLsn, true),
        ("flush_lsn", DataType::PgLsn, true),
        ("replay_lsn", DataType::PgLsn, true),
        ("write_lag", DataType::Interval, true),
        ("flush_lag", DataType::Interval, true),
        ("replay_lag", DataType::Interval, true),
        ("sync_priority", DataType::Int, true),
        ("sync_state", DataType::Text, false),
        ("reply_time", DataType::Timestamptz, true),
    ])
}

pub(crate) fn synth_pg_stat_replication(_cat: &Catalog) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    (pg_stat_replication_schema(), Vec::new())
}

pub(crate) fn pg_replication_slots_schema() -> Vec<ColumnSchema> {
    columns(&[
        ("slot_name", DataType::Name, false),
        ("plugin", DataType::Name, true),
        ("slot_type", DataType::Text, false),
        ("datoid", DataType::Oid, true),
        ("database", DataType::Name, true),
        ("temporary", DataType::Bool, false),
        ("active", DataType::Bool, false),
        ("active_pid", DataType::Int, true),
        ("xmin", DataType::Xid, true),
        ("catalog_xmin", DataType::Xid, true),
        ("restart_lsn", DataType::PgLsn, true),
        ("confirmed_flush_lsn", DataType::PgLsn, true),
        ("wal_status", DataType::Text, true),
        ("safe_wal_size", DataType::BigInt, true),
        ("two_phase", DataType::Bool, false),
        ("two_phase_at", DataType::PgLsn, true),
        ("inactive_since", DataType::Timestamptz, true),
        ("conflicting", DataType::Bool, true),
        ("invalidation_reason", DataType::Text, true),
        ("failover", DataType::Bool, false),
        ("synced", DataType::Bool, false),
    ])
}

/// The slots the catalog records, none active. `wal_status` reads
/// `unreserved`, PostgreSQL's word for a slot holding no WAL back, which is
/// the truth here: SPG keeps the record, not the reservation. A logical
/// slot is the session database's; a physical one is no database's.
pub(crate) fn synth_pg_replication_slots(eng: &Engine) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let database = eng.session_param("spg.database").unwrap_or("spg");
    let datoid = super::current_database_oid(eng);
    let rows = (eng.active_catalog().replication_slots().iter())
        .map(|(name, (plugin, slot_type))| {
            let logical = slot_type == "logical";
            let (null, f) = (Value::Null, Value::Bool(false));
            Row::new(alloc::vec![
                Value::text(name.clone()),
                if plugin.is_empty() {
                    Value::Null
                } else {
                    Value::text(plugin.clone())
                },
                Value::text(slot_type.clone()),
                if logical {
                    Value::BigInt(datoid)
                } else {
                    Value::Null
                },
                if logical {
                    Value::text(database)
                } else {
                    Value::Null
                },
                f.clone(),
                f.clone(),
                null.clone(),
                null.clone(),
                null.clone(),
                null.clone(),
                null.clone(),
                Value::text("unreserved"),
                null.clone(),
                f.clone(), // two_phase
                null.clone(),
                null.clone(), // inactive_since: when a slot went idle is not recorded
                if logical { f.clone() } else { null.clone() }, // conflicting
                null,
                f.clone(), // failover
                f,         // synced
            ])
        })
        .collect();
    (pg_replication_slots_schema(), rows)
}
