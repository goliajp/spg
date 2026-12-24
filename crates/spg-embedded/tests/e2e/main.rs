//! v7.20 test-speed A — spg-embedded integration tests
//! merged into one target: one link instead of one per file,
//! libtest parallelises modules in-process.

#[path = "../common/mod.rs"]
mod common;

mod e2e_auto_compact;
#[macro_use]
mod wait_until;
mod copy_import_903;
mod e2e_background_freezer;
mod e2e_chaos;
mod e2e_checkpoint_cow;
mod e2e_checkpoint_crash_window_920;
mod e2e_cold_keys_reopen_920;
mod e2e_cold_rows_reopen_920;
mod e2e_cold_scan_single_file;
mod e2e_cold_tier_manifest;
mod e2e_compaction_files_920;
mod e2e_copy_lock_refusals_920;
mod e2e_embedded_keyed_redo_920;
mod e2e_embedded_volatile_replay_920;

mod e2e_array_view_920;
mod e2e_explain_hook;
mod e2e_file_lock;
mod e2e_freeze_visible;
mod e2e_legacy_wal_crc_920;
mod e2e_legacy_wal_zero_hole_920;
mod e2e_metrics;
mod e2e_mysql_hex_log_920;
mod e2e_mysql_printed_replay_920;
mod e2e_mysql_session_reads_920;
mod e2e_mysql_session_replay_920;
mod e2e_mysql_wal_lexing_920;
mod e2e_open_path;
mod e2e_persistence;
mod e2e_pg_session_log_920;
mod e2e_pitr_retention;
mod e2e_prepare_bind;
mod e2e_replay_perf_probe;
mod e2e_revert;
mod e2e_shadowed_type_reopen_920;
mod e2e_single_file_wal_upgrade_crash_920;
mod e2e_single_file_wal_upgrade_kill9_920;
mod e2e_typed_query;
mod e2e_values_view_920;
mod e2e_vector;
mod e2e_wal_chunk_order_clock_rollback_920;
mod e2e_wal_unsynced_tail_920;
mod e2e_wal_v4_pitr;
mod e2e_warm_up;
mod e2e_with_transaction;
mod mailrs_round13;
mod mailrs_round14;
mod mailrs_round15_16;
mod mailrs_round17;
mod mailrs_round21;
mod mailrs_round24;
mod mailrs_round29;
