//! Single-file integration tests of this crate, linked as one binary:
//! each standalone test file was its own executable and its own copy of
//! the whole dependency graph on disk. Tests that set environment
//! variables or other process-wide state stay standalone.

#[path = "../common/mod.rs"]
mod common;

mod array_elements_920;
mod array_fill_typed_null_920;
mod case_mapping_920;
mod cast_overflow_920;
mod catalog_internal_types_920;
mod catalog_regclass_920;
mod catalog_type_columns_920;
mod constant_conjuncts_920;
mod constraint_index_rename_920;
mod control_functions_920;
mod copy_from_file_round249;
mod created_database_deps_920;
mod created_database_index_functions_920;
mod created_database_names_920;
mod created_database_partitions_920;
mod created_database_types_920;
mod created_database_views_920;
mod deparse_operators_920;
mod deparse_subscript_920;
mod dml_crash_matrix_round183;
mod en_us_index_upgrade_920;
mod fk_created_database_920;
mod fk_update_statement_triggers_920;
mod function_arg_types_920;
mod hash_partition_placement_920;
mod json_checkpoint_v7387;
mod long_array_checkpoint_920;
mod merge_target_name_920;
mod monitoring_view_columns_920;
mod mysql_zero_date_reads_920;
mod overlaps_920;
mod overload_string_types_920;
mod partition_constraint_920;
mod partitioned_table_classes_920;
mod pg_lsn_column_920;
mod range_columns_920;
mod redo_tombstone_recovery;
mod redo_typed_values_920;
mod reindex_after_crash_920;
mod replay_older_cold_keys_920;
mod replay_older_cold_writes_920;
mod replay_older_compaction_920;
mod replay_older_dates_920;
mod replay_older_frozen_rows_920;
mod replay_older_invoker_920;
mod replay_older_merge_targets_920;
mod replay_older_mysql_log_920;
mod replay_older_position_920;
mod replay_older_public_view_writes_920;
mod replay_older_release_log_920;
mod replay_older_stored_calls_920;
mod returning_durability_round180;
mod routine_commit_crash_920;
mod srf_nested_types_920;
mod statement_frame_restart_920;
mod sync_commit_guc_round171;
mod text_typed_columns_920;
mod timestamptz_literal_zone_920;
mod tx_control_replay_920;
mod type_off_path_920;
mod unique_index_user_function_920;
mod update_from_many_matches_920;
mod upgrade_oids_920;
mod vector_subscripts_920;
mod window_range_nulls_920;
mod writing_selects_920;
