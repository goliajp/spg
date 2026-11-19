//! 9.2.0 — the `pg_stat_get_*` names PostgreSQL 18.6 has no function
//! under are refused as PostgreSQL refuses them, `function … does not
//! exist`. SPG answered each with a zero or a NULL, which a monitoring
//! query took for a reading.

use spg_engine::Engine;

/// Each name, as PostgreSQL 18.6's `pg_proc` lacks it.
const INVENTED: &[&str] = &[
    "pg_stat_get_activity_start_time",
    "pg_stat_get_archiver_archived_count",
    "pg_stat_get_archiver_failed_count",
    "pg_stat_get_archiver_last_archived_time",
    "pg_stat_get_archiver_last_archived_wal",
    "pg_stat_get_archiver_last_failed_time",
    "pg_stat_get_archiver_last_failed_wal",
    "pg_stat_get_archiver_stat_reset_time",
    "pg_stat_get_backend_activity_started_at",
    "pg_stat_get_backend_leader_pid",
    "pg_stat_get_backend_pid_by_activity_start",
    "pg_stat_get_backend_query_start",
    "pg_stat_get_backend_role",
    "pg_stat_get_bgwriter_buf_written_checkpoints",
    "pg_stat_get_bgwriter_requested_checkpoints",
    "pg_stat_get_bgwriter_timed_checkpoints",
    "pg_stat_get_buf_fsync_backend",
    "pg_stat_get_buf_written_backend",
    "pg_stat_get_checkpoint_sync_time",
    "pg_stat_get_checkpoint_write_time",
    "pg_stat_get_client_addr",
    "pg_stat_get_idx_scan",
    "pg_stat_get_idx_tup_fetch",
    "pg_stat_get_idx_tup_read",
    "pg_stat_get_last_idx_scan",
    "pg_stat_get_last_scan",
    "pg_stat_get_lastidxscan",
    "pg_stat_get_progress_command",
    "pg_stat_get_progress_datid",
    "pg_stat_get_progress_info_start",
    "pg_stat_get_progress_pid",
    "pg_stat_get_progress_relid",
    "pg_stat_get_recovery_prefetch_reset_time",
    "pg_stat_get_seq_scan",
    "pg_stat_get_seq_scan_pos",
    "pg_stat_get_seq_tup_read",
    "pg_stat_get_slru_blks_exists",
    "pg_stat_get_slru_blks_hit",
    "pg_stat_get_slru_blks_read",
    "pg_stat_get_slru_blks_written",
    "pg_stat_get_slru_blks_zeroed",
    "pg_stat_get_slru_flushes",
    "pg_stat_get_slru_stat_reset_time",
    "pg_stat_get_slru_truncates",
    "pg_stat_get_stat_snapshot_timestamp",
    "pg_stat_get_tid_scan_pos",
    "pg_stat_get_wal_buffers_full",
    "pg_stat_get_wal_bytes",
    "pg_stat_get_wal_fpi",
    "pg_stat_get_wal_receivers",
    "pg_stat_get_wal_records",
    "pg_stat_get_wal_sync",
    "pg_stat_get_wal_sync_time",
    "pg_stat_get_wal_write",
    "pg_stat_get_wal_write_time",
];

#[test]
fn a_stat_function_postgresql_does_not_have_does_not_exist() {
    let mut e = Engine::new();
    for name in INVENTED {
        for call in [format!("SELECT {name}()"), format!("SELECT {name}(1)")] {
            let err = e.execute(&call).expect_err(&call);
            assert!(
                format!("{err:?}").contains("does not exist"),
                "{call}: {err:?}"
            );
        }
        let listed = e.execute(&format!("SELECT 1 FROM pg_proc WHERE proname = '{name}'"));
        assert!(
            matches!(listed, Ok(spg_engine::QueryResult::Rows { ref rows, .. }) if rows.is_empty()),
            "{name} in pg_proc"
        );
    }
}
