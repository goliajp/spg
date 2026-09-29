//! v7.20 test-speed A — the 90 standalone e2e_* spg-server test
//! binaries merged into ONE integration-test target. One link
//! instead of 90, and the libtest runner parallelises across all
//! modules in-process. Each module still spawns its own
//! spg-server child on a kernel-assigned port (common::ServerBuilder
//! passes 127.0.0.1:0) and names its scratch dirs by
//! `common::unique_nanos`, so in-process concurrency is safe (the clock
//! alone repeats within a microsecond on macOS).

#[path = "../common/mod.rs"]
mod common;

mod e2e_aborted_commit_920;
mod e2e_add_column_default_920;
mod e2e_alter_rebuild;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    clippy::unreadable_literal,
    unused_mut,
    unused_variables
)]
mod e2e_analysis_time_errors_900;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::uninlined_format_args
)]
mod e2e_application_name;
mod e2e_array_type_oids_v7400;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables
)]
mod e2e_async_commit;
#[allow(unused_mut, unused_variables)]
mod e2e_audit;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::uninlined_format_args
)]
mod e2e_audit_verify;
#[allow(unused_mut, unused_variables)]
mod e2e_auth;
#[allow(unused_mut, unused_variables, clippy::uninlined_format_args)]
mod e2e_auto_analyze;
mod e2e_autovacuum_worker_round173;
#[allow(
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::manual_assert,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables
)]
mod e2e_backup;
mod e2e_backup_open_tx_920;
mod e2e_bare_column_streaming_round823;
mod e2e_boot_and_startup_settings_v7411;
mod e2e_canned_audit_round320;
#[allow(unused_mut, unused_variables, clippy::uninlined_format_args)]
mod e2e_cascade;
mod e2e_catalog_commit_witness_round795;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::manual_assert,
    clippy::uninlined_format_args,
    clippy::unreadable_literal,
    unused_mut,
    unused_variables
)]
mod e2e_chaos;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables
)]
mod e2e_chaos_async_commit;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::manual_assert,
    clippy::uninlined_format_args,
    clippy::unreadable_literal,
    unused_mut,
    unused_variables
)]
mod e2e_chaos_freeze;
#[allow(unused_mut, unused_variables, clippy::uninlined_format_args)]
mod e2e_chaos_logical;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::manual_assert,
    clippy::similar_names,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables
)]
mod e2e_chaos_netsplit;
mod e2e_checkpoint_streams_920;
mod e2e_checkpoint_wire_v7411;
mod e2e_clock_replay_920;
mod e2e_collation_survives_restart;
mod e2e_comments_920;
mod e2e_commit_disk_920;
#[allow(unsafe_code)]
mod e2e_compression_metrics;
mod e2e_concurrent_alter_920;
mod e2e_concurrent_ddl_920;
mod e2e_concurrent_recovery_920;
mod e2e_conn_attrs_round319;
mod e2e_conn_control_round318;
mod e2e_conn_identity_round317;
mod e2e_copied_tx_merge_920;
mod e2e_copy_errors_round91;
mod e2e_copy_from_file_wire_round251;
mod e2e_copy_from_wire_round250;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::uninlined_format_args
)]
mod e2e_copy_options;
mod e2e_copy_query_to_stdout_round94;
#[allow(clippy::doc_markdown, clippy::uninlined_format_args)]
mod e2e_correlated;
#[allow(clippy::doc_markdown, clippy::uninlined_format_args)]
mod e2e_cte;
mod e2e_cursor_isolation_round321;
mod e2e_cursor_lazy_round792;
mod e2e_cursor_wire_round219;
mod e2e_database_listing_900;
mod e2e_declared_types_binary_900;
mod e2e_derived_sort_work_mem_v7411;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables
)]
mod e2e_disk_watermark;
mod e2e_dml_kill_restart_matrix_round179;
mod e2e_empty_target_list_round341;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args
)]
mod e2e_empty_transaction_is_free_905;
mod e2e_error_caret_900;
mod e2e_error_position_900;
mod e2e_error_position_round95;
mod e2e_exclude_wire_round217;
#[allow(clippy::doc_markdown, clippy::uninlined_format_args)]
mod e2e_explain;
mod e2e_explain_sort_spilled_wire_v7405;
mod e2e_failing_dml_keeps_the_session_900;
mod e2e_file_access_sqlstate_round191;
#[allow(
    clippy::doc_markdown,
    clippy::cast_possible_truncation,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables
)]
mod e2e_flusher;
mod e2e_flusher_idle_gate_round176;
mod e2e_follower_920;
#[allow(
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables
)]
mod e2e_freezer;
mod e2e_from_item_describe_wire_v7410;
mod e2e_fsync_fail_round190;
mod e2e_function_signature_920;
mod e2e_function_visible_same_query;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    clippy::unreadable_literal
)]
mod e2e_fuzz;
mod e2e_gen_series_tstz_round119;
mod e2e_graceful_shutdown;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::manual_assert,
    clippy::uninlined_format_args,
    clippy::unreadable_literal,
    unused_mut,
    unused_variables
)]
mod e2e_group_commit;
mod e2e_group_commit_920;
mod e2e_half;
mod e2e_implicit_tx_multi_round803;
#[allow(unused_mut, unused_variables)]
mod e2e_index;
mod e2e_index_only_stream_round564;
mod e2e_isolation_leak_round553;
#[allow(clippy::doc_markdown, clippy::uninlined_format_args)]
mod e2e_json;
#[allow(clippy::doc_markdown, clippy::uninlined_format_args)]
mod e2e_json_path;
mod e2e_json_timestamptz_wire_v7409;
mod e2e_ledger_red_l3_v7381;
#[allow(unused_mut, unused_variables)]
mod e2e_limits;
mod e2e_logical_tx_920;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::manual_assert,
    clippy::uninlined_format_args,
    clippy::unreadable_literal,
    unused_mut,
    unused_variables,
    clippy::needless_borrow,
    clippy::needless_pass_by_value,
    clippy::empty_line_after_doc_comments
)]
mod e2e_manifest;
mod e2e_materialised_cancel_round824;
mod e2e_midstream_error_round791;
mod e2e_missing_names_920;
mod e2e_missing_position_920;
mod e2e_mysql_statement_rollback_920;
mod e2e_mysql_variable_surfaces_v7411;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args
)]
mod e2e_mysqlwire_admin;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args
)]
mod e2e_mysqlwire_auth;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args
)]
mod e2e_mysqlwire_binary_rows;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args
)]
mod e2e_mysqlwire_caching_sha2;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args
)]
mod e2e_mysqlwire_deprecate_eof_round504;
mod e2e_mysqlwire_errno_round429;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args
)]
mod e2e_mysqlwire_handshake;
mod e2e_mysqlwire_messages_v7400;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args
)]
mod e2e_mysqlwire_query;
mod e2e_mysqlwire_returning_durability_round181;
mod e2e_mysqlwire_server_defaults_v7411;
mod e2e_mysqlwire_ssl;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args
)]
mod e2e_mysqlwire_stmt;
mod e2e_native_sections_920;
mod e2e_native_sessions_920;
mod e2e_not_null_detail_round117;
mod e2e_notify_wire_round222;
mod e2e_nowal_returning_round182;
#[allow(
    clippy::doc_markdown,
    clippy::cast_possible_truncation,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables
)]
mod e2e_observability;
mod e2e_oid_comparison_900;
mod e2e_oid_numbering_920;
mod e2e_panel_collation_v7395;
mod e2e_parallel_freezer;
mod e2e_parse_analysis_wire_v7411;
#[allow(unused_mut, unused_variables)]
mod e2e_persistence;
mod e2e_pg_abort_firewall_round86;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::similar_names,
    clippy::uninlined_format_args,
    clippy::unreadable_literal,
    unused_mut,
    unused_variables
)]
mod e2e_pg_catalog;
mod e2e_pg_concurrent_tx_round283;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    clippy::unreadable_literal,
    unused_mut,
    unused_variables
)]
mod e2e_pg_copy;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::naive_bytecount,
    clippy::similar_names,
    clippy::uninlined_format_args,
    clippy::unreadable_literal,
    unused_mut,
    unused_variables
)]
mod e2e_pg_extended;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::similar_names,
    clippy::uninlined_format_args,
    clippy::unreadable_literal,
    unused_mut,
    unused_variables
)]
mod e2e_pg_scram;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    clippy::unreadable_literal,
    unused_mut,
    unused_variables
)]
mod e2e_pg_session_vars;
mod e2e_pg_tx_visibility_round84;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    clippy::unreadable_literal,
    unused_mut,
    unused_variables
)]
mod e2e_pg_vacuum;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables
)]
mod e2e_pgbouncer_compat;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::similar_names,
    clippy::uninlined_format_args,
    clippy::unreadable_literal,
    unused_mut,
    unused_variables
)]
mod e2e_pgwire;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::uninlined_format_args
)]
mod e2e_pgwire_binary_params;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::uninlined_format_args
)]
mod e2e_pgwire_client_compat;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::uninlined_format_args
)]
mod e2e_pgwire_describe;
mod e2e_pgwire_group_commit_round178;
mod e2e_pgwire_open_mode_round548;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::uninlined_format_args
)]
mod e2e_pgwire_pipelined;
mod e2e_pgwire_ssl;
mod e2e_ping;
#[allow(clippy::uninlined_format_args)]
mod e2e_prefetch;
#[allow(unused_mut, unused_variables, clippy::uninlined_format_args)]
mod e2e_prepared_wal_durability;
mod e2e_prevent_in_transaction_round794;
#[allow(unused_mut, unused_variables, clippy::uninlined_format_args)]
mod e2e_publication_ddl;
mod e2e_query;
#[allow(unused_mut, unused_variables)]
mod e2e_query_budget;
mod e2e_query_cancel;
#[allow(clippy::uninlined_format_args)]
mod e2e_query_ns_budget;
#[allow(unused_mut, unused_variables)]
mod e2e_rbac;
mod e2e_read_section_errors_920;
#[allow(clippy::doc_markdown, clippy::uninlined_format_args)]
mod e2e_recursive_cte;
mod e2e_rel_estimates_920;
#[allow(clippy::uninlined_format_args, unsafe_code)]
mod e2e_replay_only;
#[allow(
    clippy::doc_markdown,
    clippy::manual_assert,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables,
    clippy::needless_borrow,
    clippy::needless_pass_by_value,
    clippy::empty_line_after_doc_comments
)]
mod e2e_replication;
#[allow(unused_mut, unused_variables, clippy::uninlined_format_args)]
mod e2e_replication_filter;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::manual_assert,
    clippy::uninlined_format_args,
    clippy::unreadable_literal,
    unused_mut,
    unused_variables
)]
mod e2e_restore_drill;
mod e2e_returning_command_tag_round131;
mod e2e_rls_authenticated_round830;
mod e2e_role_tx_round828;
mod e2e_roles_without_tier_920;
mod e2e_row_locks_round297;
mod e2e_row_redo_920;
mod e2e_schema_catalog_surfaces_901;
#[allow(clippy::uninlined_format_args)]
mod e2e_segment_forward;
mod e2e_sequence_restart_920;
mod e2e_session_per_thread_920;
mod e2e_session_sync_commit_round172;
mod e2e_set_limit_over_the_wire_900;
mod e2e_setop_orderby_wire_round233;
mod e2e_show_isolation_round118;
mod e2e_shutdown_tells_904;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables
)]
mod e2e_slow_query_log;
mod e2e_sort_parallel_wire_v7404;
mod e2e_spawn_control_v7398;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::uninlined_format_args
)]
mod e2e_spg_stat_activity;
#[allow(unused_mut, unused_variables, clippy::uninlined_format_args)]
mod e2e_spg_statistic;
mod e2e_sq8;
mod e2e_ssi_write_skew_round832;
mod e2e_stat_query_sees_prepared_910;
mod e2e_statement_clock_900;
mod e2e_statement_timeout;
mod e2e_statistics_920;
#[allow(clippy::doc_markdown, clippy::uninlined_format_args)]
mod e2e_subqueries;
#[allow(unused_mut, unused_variables, clippy::uninlined_format_args)]
mod e2e_subscription;
mod e2e_subscription_pgwire_920;
mod e2e_table_locks_920;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables,
    clippy::needless_borrow,
    clippy::needless_pass_by_value,
    clippy::empty_line_after_doc_comments
)]
mod e2e_table_metrics;
mod e2e_tempstore_round786;
#[allow(
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables
)]
mod e2e_timeouts;
#[allow(unused_mut, unused_variables)]
mod e2e_two_tier_server;
#[allow(unused_mut, unused_variables)]
mod e2e_tx;
mod e2e_tx_single_fsync_round177;
mod e2e_unknown_column_empty_v7392;
#[allow(clippy::doc_markdown, clippy::uninlined_format_args)]
mod e2e_update_delete;
mod e2e_utility_wire_shape_v7411;
mod e2e_values_session_zone_920;
mod e2e_vector;
mod e2e_volatile_replay_920;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::uninlined_format_args
)]
mod e2e_wait_events;
#[allow(unused_mut, unused_variables, clippy::uninlined_format_args)]
mod e2e_wait_pos;
#[allow(unused_mut, unused_variables)]
mod e2e_wal;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::uninlined_format_args,
    clippy::doc_markdown,
    unused_mut,
    unused_variables
)]
mod e2e_wal_binary;
#[allow(unsafe_code)]
mod e2e_wal_compression;
mod e2e_wal_damaged_tail_904;
mod e2e_wal_fsync_global_tx_round304;
#[allow(unused_mut, unused_variables, clippy::uninlined_format_args)]
mod e2e_wal_level;
mod e2e_wal_lsn_round476;
mod e2e_wal_sessions_920;
#[allow(clippy::uninlined_format_args, unsafe_code)]
mod e2e_wal_tee;
mod e2e_wbuf_flush_round798;
#[allow(clippy::doc_markdown, clippy::uninlined_format_args)]
mod e2e_window;
#[allow(clippy::doc_markdown, clippy::float_cmp, clippy::uninlined_format_args)]
mod e2e_window_ext;
#[allow(clippy::doc_markdown, clippy::float_cmp, clippy::uninlined_format_args)]
mod e2e_window_frames;
mod e2e_window_sqlstate_wire_round230;
#[path = "../../src/tempstore.rs"]
mod tempstore_shim;

#[allow(unsafe_code)]
mod chaos_compact_atomic;
#[allow(unsafe_code)]
mod chaos_wal_compression_torn_write;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::doc_overindented_list_items,
    clippy::manual_assert,
    clippy::uninlined_format_args,
    clippy::unnecessary_debug_formatting,
    clippy::unreadable_literal,
    unused_mut,
    unused_variables
)]
mod cross_version_compat;
mod e2e_autocommit_row_locks_903;
mod e2e_connection_limits_904;
mod e2e_copy_903;
mod e2e_merge_pipeline_903;
mod e2e_observability_904;
mod e2e_statement_atomicity_903;
mod e2e_text_key_writes_903;
mod e2e_volatile_inputs_survive_restart_904;

/// Scratch directories are named by `common::unique_nanos`: calls that
/// land in the same clock tick must still get different names.
#[test]
fn scratch_names_never_repeat_within_a_clock_tick() {
    let names: Vec<u128> = (0..10_000).map(|_| common::unique_nanos()).collect();
    assert!(names.windows(2).all(|w| w[0] < w[1]));
}
