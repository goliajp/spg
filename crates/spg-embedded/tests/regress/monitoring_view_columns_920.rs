//! 9.2.0 — the monitoring views have PostgreSQL 18.6's columns:
//! `pg_stat_bgwriter` no longer carries the checkpoint counters PostgreSQL
//! 17 moved to `pg_stat_checkpointer`, `pg_stat_io` counts bytes per
//! operation, and the progress, replication and slot views have the
//! columns PostgreSQL 18 added. Expected lists are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

#[test]
fn monitoring_views_have_postgresqls_columns() {
    let mut db = Database::open_in_memory();
    let mut wrong = Vec::new();
    for (view, want) in [
        (
            "pg_stat_bgwriter",
            "buffers_clean bigint, maxwritten_clean bigint, buffers_alloc bigint, stats_reset timestamp with time zone",
        ),
        (
            "pg_stat_io",
            "backend_type text, object text, context text, reads bigint, read_bytes numeric, read_time double precision, writes bigint, write_bytes numeric, write_time double precision, writebacks bigint, writeback_time double precision, extends bigint, extend_bytes numeric, extend_time double precision, hits bigint, evictions bigint, reuses bigint, fsyncs bigint, fsync_time double precision, stats_reset timestamp with time zone",
        ),
        (
            "pg_stat_progress_vacuum",
            "pid integer, datid oid, datname name, relid oid, phase text, heap_blks_total bigint, heap_blks_scanned bigint, heap_blks_vacuumed bigint, index_vacuum_count bigint, max_dead_tuple_bytes bigint, dead_tuple_bytes bigint, num_dead_item_ids bigint, indexes_total bigint, indexes_processed bigint, delay_time double precision",
        ),
        (
            "pg_stat_progress_analyze",
            "pid integer, datid oid, datname name, relid oid, phase text, sample_blks_total bigint, sample_blks_scanned bigint, ext_stats_total bigint, ext_stats_computed bigint, child_tables_total bigint, child_tables_done bigint, current_child_table_relid oid, delay_time double precision",
        ),
        (
            "pg_stat_replication",
            "pid integer, usesysid oid, usename name, application_name text, client_addr inet, client_hostname text, client_port integer, backend_start timestamp with time zone, backend_xmin xid, state text, sent_lsn pg_lsn, write_lsn pg_lsn, flush_lsn pg_lsn, replay_lsn pg_lsn, write_lag interval, flush_lag interval, replay_lag interval, sync_priority integer, sync_state text, reply_time timestamp with time zone",
        ),
        (
            "pg_replication_slots",
            "slot_name name, plugin name, slot_type text, datoid oid, database name, temporary boolean, active boolean, active_pid integer, xmin xid, catalog_xmin xid, restart_lsn pg_lsn, confirmed_flush_lsn pg_lsn, wal_status text, safe_wal_size bigint, two_phase boolean, two_phase_at pg_lsn, inactive_since timestamp with time zone, conflicting boolean, invalidation_reason text, failover boolean, synced boolean",
        ),
    ] {
        let sql = format!(
            "SELECT string_agg(attname || ' ' || format_type(atttypid, atttypmod), ', ' \
             ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'pg_catalog.{view}'::regclass \
             AND attnum > 0"
        );
        let got = db.query(&sql).map(|r| r[0][0].clone());
        if got.as_ref().ok() != Some(&Value::text(want)) {
            wrong.push(format!("{view}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // a physical slot is no database's
    db.execute("SELECT pg_create_physical_replication_slot('zs')")
        .unwrap();
    let rows = db
        .query(
            "SELECT coalesce(datoid::text, 'NULL') || ' ' || coalesce(database::text, 'NULL') || ' ' \
             || two_phase::text || ' ' || coalesce(conflicting::text, 'NULL') FROM pg_replication_slots",
        )
        .unwrap();
    assert_eq!(rows[0][0], Value::text("NULL NULL false NULL"));
    let io = db
        .query("SELECT sum(read_bytes)::text FROM pg_stat_io")
        .unwrap();
    assert_eq!(io[0][0], Value::text("0"));
}
