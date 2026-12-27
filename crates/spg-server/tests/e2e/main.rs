// CARVE-OUT: one `mod` line per e2e test file of this single test target
#[path = "../common/mod.rs"]
mod common;
mod e2e_aborted_commit_920;
mod e2e_absent_collation_920;
mod e2e_access_method_stubs_920;
mod e2e_aclexplode_920;
mod e2e_add_column_default_920;
mod e2e_add_column_if_not_exists_920;
mod e2e_advisory_locks_held_920;
mod e2e_advisory_shared_920;
mod e2e_aggregate_acl_920;
mod e2e_aggregate_arg_correlated_subquery_920;
mod e2e_aggregate_over_no_rows_920;
mod e2e_aggregate_support_functions_920;
mod e2e_aliased_table_reference_920;
mod e2e_all_procedures_grant_920;
mod e2e_alter_collation_rekey_920;
mod e2e_alter_column_set_data_type_920;
mod e2e_alter_domain_set_schema_920;
mod e2e_alter_function_overloads_920;
mod e2e_alter_hierarchy_920;
mod e2e_alter_operator_920;
mod e2e_alter_rebuild;
mod e2e_alter_relation_kind_920;
mod e2e_alter_schema_db_create_920;
mod e2e_alter_subscription_920;
mod e2e_alter_type_dead_versions_920;
mod e2e_ambiguous_columns_920;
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
mod e2e_analyze_list_920;
mod e2e_application_name;
mod e2e_array_2d_upgrade_920;
mod e2e_array_agg_all_null_type_920;
mod e2e_array_agg_of_arrays_920;
mod e2e_array_agg_smallint_type_920;
mod e2e_array_bounds_920;
mod e2e_array_columns_920;
mod e2e_array_concat_920;
mod e2e_array_fill_920;
mod e2e_array_literal_caret_920;
mod e2e_array_subquery_position_920;
mod e2e_array_type_oids_v7400;
mod e2e_arrays_of_rows_920;
mod e2e_assignment_casts_920;
mod e2e_assignment_defaults_920;
mod e2e_assignment_sources_920;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables
)]
mod e2e_async_commit;
mod e2e_attnum_920;
mod e2e_attribute_calls_920;
mod e2e_audit;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::uninlined_format_args
)]
mod e2e_audit_verify;
mod e2e_auth;
mod e2e_auto_analyze;
mod e2e_autovacuum_worker_round173;
mod e2e_available_extensions_920;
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
mod e2e_before_row_triggers_920;
mod e2e_begin_after_chain_920;
mod e2e_binary_results_920;
mod e2e_binary_timestamps_920;
mod e2e_bind_param_input_920;
mod e2e_bind_session_zone_920;
mod e2e_bit_types_920;
mod e2e_body_collations_920;
mod e2e_body_row_waits_920;
mod e2e_boot_and_startup_settings_v7411;
mod e2e_bound_collations_920;
mod e2e_bound_timestamp_paths_920;
mod e2e_bound_write_text_920;
mod e2e_bound_writing_selects_920;
mod e2e_bpchar_in_subquery_920;
mod e2e_bpchar_index_lookup_920;
mod e2e_bpchar_redo_920;
mod e2e_bpchar_regex_920;
mod e2e_bpchar_text_compare_920;
mod e2e_builtin_collation_order_920;
mod e2e_builtin_descriptions_920;
mod e2e_builtin_function_takeover_920;
mod e2e_builtin_functions_pinned_920;
mod e2e_builtin_implicit_args_920;
mod e2e_builtin_named_operators_920;
mod e2e_builtin_objects_920;
mod e2e_builtin_type_usage_920;
mod e2e_builtin_types_920;
mod e2e_call_checks_920;
mod e2e_call_privilege_920;
mod e2e_call_refusals_920;
mod e2e_canned_audit_round320;
mod e2e_cascade;
mod e2e_cascade_generated_column_once_920;
mod e2e_case_ascii_collations_920;
mod e2e_case_c_database_920;
mod e2e_case_map_iota_subscript_920;
mod e2e_case_name_text_920;
mod e2e_case_null_branch_920;
mod e2e_case_user_types_920;
mod e2e_cast_constants_920;
mod e2e_cast_exists_920;
mod e2e_cast_literal_caret_920;
mod e2e_catalog_acls_920;
mod e2e_catalog_column_types_920;
mod e2e_catalog_commit_witness_round795;
mod e2e_catalog_init_privs_920;
mod e2e_catalog_qualified_calls_920;
mod e2e_catalog_quoting_920;
mod e2e_catalog_system_columns_920;
mod e2e_catalog_views_920;
mod e2e_catalog_whole_row_920;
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
mod e2e_char_array_lengths_920;
mod e2e_check_default_functions_920;
mod e2e_check_names_restart_920;
mod e2e_checkpoint_defaults_920;
mod e2e_checkpoint_streams_920;
mod e2e_checkpoint_user_920;
mod e2e_checkpoint_wire_v7411;
mod e2e_clause_refusals_920;
mod e2e_clock_keyword_function_920;
mod e2e_clock_replay_920;
mod e2e_cluster_index_920;
mod e2e_cold_rows_restart_920;
mod e2e_collate_en_us_symbols_920;
mod e2e_collate_operand_types_920;
mod e2e_collated_literal_type_920;
mod e2e_collated_text_no_pad_920;
mod e2e_collation_identity_920;
mod e2e_collation_missing_sqlstate_920;
mod e2e_collation_names_920;
mod e2e_collation_positions_920;
mod e2e_collation_review_920;
mod e2e_collation_runtime_920;
mod e2e_collation_survives_restart;
mod e2e_collation_upgrade_920;
mod e2e_collations_920;
mod e2e_column_collations_920;
mod e2e_column_constraint_names_920;
mod e2e_column_first_920;
mod e2e_column_grantor_920;
mod e2e_column_grants_920;
mod e2e_column_hint_920;
mod e2e_column_statistics_920;
mod e2e_column_storage_920;
mod e2e_comments_920;
mod e2e_commit_disk_920;
#[allow(unsafe_code)]
mod e2e_compaction_files_920;
mod e2e_composite_array_in_subquery_920;
mod e2e_composite_array_join_keys_920;
mod e2e_composite_collation_restart_920;
mod e2e_composite_error_places_920;
mod e2e_composite_fields_920;
mod e2e_composite_index_locale_order_920;
mod e2e_composite_index_order_920;
mod e2e_composite_join_keys_920;
mod e2e_composite_outer_in_subquery_920;
mod e2e_composite_range_bounds_920;
mod e2e_composite_returns_920;
mod e2e_composite_targets_920;
mod e2e_composite_typmods_920;
mod e2e_composite_unique_detail_920;
mod e2e_composite_unique_keys_920;
#[allow(unsafe_code)]
mod e2e_compression_metrics;
mod e2e_concat_types_920;
mod e2e_concurrent_alter_920;
mod e2e_concurrent_ddl_920;
mod e2e_concurrent_recovery_920;
mod e2e_conflict_names_920;
mod e2e_conn_attrs_round319;
mod e2e_conn_control_round318;
mod e2e_conn_identity_round317;
mod e2e_connection_endpoints_920;
mod e2e_constant_index_keys_920;
mod e2e_constraints_after_references_920;
mod e2e_conversions_920;
mod e2e_copied_tx_merge_920;
mod e2e_copies_see_in_place_writes_920;
mod e2e_copy_bool_on_920;
mod e2e_copy_errors_round91;
mod e2e_copy_freeze_920;
mod e2e_copy_from_file_wire_round251;
mod e2e_copy_from_wire_round250;
mod e2e_copy_lock_refusals_920;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::uninlined_format_args
)]
mod e2e_copy_options;
mod e2e_copy_past_errors_log_920;
mod e2e_copy_query_to_stdout_round94;
mod e2e_copy_row_context_920;
mod e2e_copy_row_readings_920;
mod e2e_copy_takes_committed_tables_920;
mod e2e_copy_target_bound_920;
mod e2e_correlated;
mod e2e_correlated_key_types_920;
mod e2e_correlated_system_columns_920;
mod e2e_cross_database_drops_920;
mod e2e_cte;
mod e2e_cte_qualified_namesakes_920;
mod e2e_cte_session_920;
mod e2e_cte_write_copy_tx_920;
mod e2e_cte_write_visibility_920;
mod e2e_cumulative_stats_920;
mod e2e_current_of_920;
mod e2e_current_of_views_920;
mod e2e_current_query_920;
mod e2e_cursor_as_its_query_920;
mod e2e_cursor_bound_920;
mod e2e_cursor_isolation_round321;
mod e2e_cursor_lazy_round792;
mod e2e_cursor_wire_round219;
mod e2e_database_listing_900;
mod e2e_database_numbers_920;
mod e2e_database_objects_920;
mod e2e_database_size_920;
mod e2e_date_minus_literal_920;
mod e2e_datetime_arrays_920;
mod e2e_datetime_range_edges_920;
mod e2e_ddl_error_positions_920;
mod e2e_deadlock_victim_920;
mod e2e_declaration_gaps_920;
mod e2e_declare_cursor_920;
mod e2e_declare_positions_920;
mod e2e_declared_array_dims_920;
mod e2e_declared_collation_names_920;
mod e2e_declared_types_binary_900;
mod e2e_default_collate_920;
mod e2e_default_privileges_920;
mod e2e_default_text_920;
mod e2e_default_wal_920;
mod e2e_deferred_parse_refusals_920;
mod e2e_delete_using_columns_920;
mod e2e_deparse_off_path_920;
mod e2e_depend_on_functions_920;
mod e2e_depend_on_functions_any_path_920;
mod e2e_depend_on_routine_bodies_920;
mod e2e_dependency_notices_920;
mod e2e_dependent_renames_920;
mod e2e_derived_column_check_920;
mod e2e_derived_column_types_920;
mod e2e_derived_join_filters_920;
mod e2e_derived_label_920;
mod e2e_derived_repeated_names_920;
mod e2e_derived_runs_once_920;
mod e2e_derived_sort_work_mem_v7411;
mod e2e_derived_text_case_920;
mod e2e_discard_temp_920;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables
)]
mod e2e_disk_watermark;
mod e2e_distinct_aggregate_collation_920;
mod e2e_distinct_order_collate_920;
mod e2e_dml_function_calls_920;
mod e2e_dml_kill_restart_matrix_round179;
mod e2e_domain_check_functions_920;
mod e2e_domain_constraints_920;
mod e2e_domain_default_input_920;
mod e2e_domain_defaults_920;
mod e2e_domain_enum_extremes_920;
mod e2e_domain_modifiers_920;
mod e2e_domain_over_composite_920;
mod e2e_domain_over_enum_920;
mod e2e_domain_typmod_vector_dims_920;
mod e2e_domain_violations_920;
mod e2e_drop_column_920;
mod e2e_drop_column_cascade_920;
mod e2e_drop_function_builtin_first_920;
mod e2e_drop_function_deps_920;
mod e2e_drop_function_domain_default_920;
mod e2e_drop_function_more_dependents_920;
mod e2e_drop_if_exists_notices_920;
mod e2e_drop_matview_dependents_920;
mod e2e_drop_other_temp_view_920;
mod e2e_drop_procedure_caret_920;
mod e2e_drop_role_deps_920;
mod e2e_drop_schema_dependents_920;
mod e2e_drop_schema_operators_notice_920;
mod e2e_drop_schema_order_920;
mod e2e_drop_sequence_deps_920;
mod e2e_drop_subscription_notice_920;
mod e2e_drop_tables_920;
mod e2e_drop_takes_constraints_920;
mod e2e_drop_view_routines_920;
mod e2e_dump_array_types_920;
mod e2e_dump_query_shapes_920;
mod e2e_dup_primary_key_920;
mod e2e_duplicate_fk_names_920;
mod e2e_duplicate_name_off_path_920;
mod e2e_duplicate_table_name_920;
mod e2e_elem_array_functions_920;
mod e2e_empty_array_subquery_920;
mod e2e_empty_grouping_set_920;
mod e2e_empty_target_list_round341;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args
)]
mod e2e_empty_transaction_is_free_905;
mod e2e_empty_tsquery_920;
mod e2e_en_us_index_upgrade_920;
mod e2e_enum_array_order_920;
mod e2e_enum_arrays_920;
mod e2e_enum_case_order_920;
mod e2e_enum_cast_deparse_920;
mod e2e_enum_cast_order_920;
mod e2e_enum_default_path_920;
mod e2e_enum_domain_operators_920;
mod e2e_enum_join_order_920;
mod e2e_enum_operator_errors_920;
mod e2e_enum_range_restart_920;
mod e2e_enum_type_oid_920;
mod e2e_epq_keyless_table_920;
mod e2e_epq_link_overflow_920;
mod e2e_epq_reinserted_key_920;
mod e2e_error_caret_900;
mod e2e_error_position_900;
mod e2e_error_position_gaps_920;
mod e2e_error_position_round95;
mod e2e_error_wording_920;
mod e2e_event_trigger_command_functions_920;
mod e2e_event_triggers_920;
mod e2e_exception_undoes_table_change_920;
mod e2e_exclude_wire_round217;
mod e2e_exclusion_constraint_dump_920;
mod e2e_execute_char_param_920;
mod e2e_execute_error_positions_920;
mod e2e_execute_in_tx_920;
#[allow(clippy::doc_markdown, clippy::uninlined_format_args)]
mod e2e_explain;
mod e2e_explain_expression_index_920;
mod e2e_explain_function_scan_920;
mod e2e_explain_join_filters_920;
mod e2e_explain_merge_tx_920;
mod e2e_explain_scan_quals_920;
mod e2e_explain_sort_spilled_wire_v7405;
mod e2e_explain_typed_filters_920;
mod e2e_explicit_operator_920;
mod e2e_exported_snapshot_920;
mod e2e_expr_index_older_920;
mod e2e_extended_select_privileges_920;
mod e2e_extended_view_reads_920;
mod e2e_extension_arrays_920;
mod e2e_extension_type_wire_920;
mod e2e_failed_block_releases_920;
mod e2e_failed_draws_crash_920;
mod e2e_failing_dml_keeps_the_session_900;
mod e2e_fastpath_920;
mod e2e_field_call_920;
mod e2e_file_access_sqlstate_round191;
mod e2e_fired_row_waits_920;
mod e2e_fk_cascade_transitions_920;
mod e2e_fk_checked_last_920;
mod e2e_fk_child_row_triggers_920;
#[allow(
    clippy::doc_markdown,
    clippy::cast_possible_truncation,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables
)]
mod e2e_fk_internal_triggers_920;
mod e2e_fk_parent_actions_920;
mod e2e_float_to_wide_numeric_920;
mod e2e_flusher;
mod e2e_flusher_idle_gate_round176;
mod e2e_folded_constant_types_920;
mod e2e_follower_920;
mod e2e_follower_client_statements_920;
mod e2e_follower_position_920;
mod e2e_follower_read_only_920;
mod e2e_follower_refused_record_920;
mod e2e_follower_replay_upto_920;
mod e2e_follower_sessions_920;
mod e2e_follower_stops_920;
mod e2e_follower_ways_on_920;
mod e2e_fraction_rounding_920;
#[allow(
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables
)]
mod e2e_freezer;
mod e2e_from_call_subquery_args_920;
mod e2e_from_function_rights_920;
mod e2e_from_item_describe_wire_v7410;
mod e2e_fromless_correlated_subquery_920;
mod e2e_fsync_fail_round190;
mod e2e_fts_english_stem_920;
mod e2e_function_arg_declared_type_920;
mod e2e_function_index_upgrade_920;
mod e2e_function_notices_920;
mod e2e_function_sequences_920;
mod e2e_function_set_in_block_920;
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
mod e2e_generate_series_types_920;
mod e2e_graceful_shutdown;
mod e2e_grant_all_in_schema_920;
mod e2e_grant_sequence_as_table_920;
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
mod e2e_group_by_subquery_920;
mod e2e_group_commit;
mod e2e_group_commit_920;
mod e2e_grouped_join_spellings_920;
mod e2e_grouped_outer_refs_920;
mod e2e_grouped_spellings_920;
mod e2e_grouped_subquery_names_920;
mod e2e_half;
mod e2e_halfvec_920;
mod e2e_hba_file_rules_920;
mod e2e_host_row_waits_920;
mod e2e_hstore_untyped_920;
mod e2e_icu_collation_order_920;
mod e2e_identifier_truncation_920;
mod e2e_immutable_expressions_920;
mod e2e_implicit_tx_multi_round803;
mod e2e_in_place_ctes_920;
mod e2e_in_type_mismatch_920;
mod e2e_index;
mod e2e_index_auto_names_920;
mod e2e_index_functions_read_920;
mod e2e_index_key_collation_920;
mod e2e_index_key_name_position_920;
mod e2e_index_only_stream_round564;
mod e2e_index_user_collation_920;
mod e2e_index_user_collation_lookup_920;
mod e2e_info_schema_domains_920;
mod e2e_info_schema_user_collations_920;
mod e2e_information_schema_helper_calls_920;
mod e2e_information_schema_helpers_920;
mod e2e_information_schema_user_table_920;
mod e2e_inheritance_scan_920;
mod e2e_internal_array_names_920;
mod e2e_internal_settings_920;
mod e2e_interval_epoch_year_920;
mod e2e_interval_fraction_round_920;
mod e2e_interval_generic_typmod_920;
mod e2e_interval_input_920;
mod e2e_interval_typmod_920;
mod e2e_inverse_trig_920;
mod e2e_isolation_leak_round553;
mod e2e_join_collation_920;
mod e2e_join_filters_920;
mod e2e_join_same_names_920;
#[allow(clippy::doc_markdown, clippy::uninlined_format_args)]
mod e2e_json;
mod e2e_json_arg_types_920;
mod e2e_json_array_elements_type_920;
mod e2e_json_cast_arg_types_920;
mod e2e_json_input_errors_920;
mod e2e_json_key_position_920;
#[allow(clippy::doc_markdown, clippy::uninlined_format_args)]
mod e2e_json_path;
mod e2e_json_timestamptz_wire_v7409;
mod e2e_json_verbatim_920;
mod e2e_jsonb_insert_error_920;
mod e2e_jsonb_numeric_equality_920;
mod e2e_jsonpath_position_920;
mod e2e_key_determined_subquery_920;
mod e2e_key_include_920;
mod e2e_key_name_case_restart_920;
mod e2e_key_part_prefix_restart_920;
mod e2e_key_wait_holds_table_920;
mod e2e_keyword_attr_names_920;
mod e2e_language_ddl_920;
mod e2e_large_object_correlated_920;
mod e2e_large_object_plpgsql_920;
mod e2e_large_object_privileges_920;
mod e2e_large_object_subqueries_920;
mod e2e_lateral_item_types_920;
mod e2e_lateral_outer_reads_920;
mod e2e_lateral_typed_args_920;
mod e2e_lateral_with_920;
mod e2e_ledger_red_l3_v7381;
mod e2e_limit_offset_null_920;
mod e2e_limit_offset_param_values_920;
mod e2e_limits;
mod e2e_local_setting_query_920;
mod e2e_lock_timeout_next_statement_920;
mod e2e_lock_wait_context_920;
mod e2e_lock_wait_reads_920;
mod e2e_lock_wait_sleeps_920;
mod e2e_logical_tx_920;
mod e2e_login_limits_920;
mod e2e_lone_literal_call_920;
mod e2e_long_loop_cancel_920;
mod e2e_maintain_privileges_920;
mod e2e_maintain_system_tables_920;
mod e2e_maintenance_search_path_920;
mod e2e_maintenance_yields_920;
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
mod e2e_matview_restart_920;
mod e2e_merge_before_row_order_920;
mod e2e_merge_foreign_keys;
mod e2e_merge_in_with_920;
mod e2e_merge_returning_describe_920;
mod e2e_merge_returning_system_columns_920;
mod e2e_merge_row_keys_920;
mod e2e_merge_source_spellings_920;
mod e2e_merge_values_920;
mod e2e_midstream_error_round791;
mod e2e_misplaced_calls_920;
mod e2e_missing_names_920;
mod e2e_missing_position_920;
mod e2e_multi_level_partitions_920;
mod e2e_multidim_arrays_920;
mod e2e_multidim_slice_920;
mod e2e_multirange_input_920;
mod e2e_mysql_admin_stmts_commit_920;
mod e2e_mysql_alter_view_as_920;
mod e2e_mysql_analyze_missing_table_920;
mod e2e_mysql_analyze_table_name_920;
mod e2e_mysql_bad_ddl_does_not_commit_920;
mod e2e_mysql_binary_920;
mod e2e_mysql_binary_literal_with_char_column_charset_920;
mod e2e_mysql_bitnot_binary_920;
mod e2e_mysql_bound_limit_920;
mod e2e_mysql_bound_writing_selects_920;
mod e2e_mysql_cancel_statement_920;
mod e2e_mysql_case_when_int_920;
mod e2e_mysql_checksum_table_920;
mod e2e_mysql_compound_interval_920;
mod e2e_mysql_ctas_920;
mod e2e_mysql_ctas_derived_920;
mod e2e_mysql_ctas_names_920;
mod e2e_mysql_ctas_time_precision_920;
mod e2e_mysql_ctas_union_920;
mod e2e_mysql_date_add_microsecond_920;
mod e2e_mysql_ddl_crash_920;
mod e2e_mysql_distinct_order_920;
mod e2e_mysql_format_decimal_920;
mod e2e_mysql_found_rows_920;
mod e2e_mysql_fraction_rounding_920;
mod e2e_mysql_from_unixtime_range_920;
mod e2e_mysql_get_lock_waits_920;
mod e2e_mysql_having_filter_920;
mod e2e_mysql_identity_920;
mod e2e_mysql_index_if_not_exists_920;
mod e2e_mysql_index_key_shape_920;
mod e2e_mysql_index_prefix_920;
mod e2e_mysql_invalid_view_920;
mod e2e_mysql_join_order_920;
mod e2e_mysql_join_temporal_with_string_920;
mod e2e_mysql_key_names_920;
mod e2e_mysql_label_case_920;
mod e2e_mysql_lock_tables_blocks_writer_920;
mod e2e_mysql_lock_tables_holes_920;
mod e2e_mysql_long_names_920;
mod e2e_mysql_mixed_case_key_920;
mod e2e_mysql_no_auto_value_on_zero_920;
mod e2e_mysql_nonstrict_update_null_920;
mod e2e_mysql_prefixed_unique_replay_920;
mod e2e_mysql_privacy_920;
mod e2e_mysql_processlist_idle_920;
mod e2e_mysql_regexp_errors_920;
mod e2e_mysql_regexp_metadata_920;
mod e2e_mysql_regexp_position_args_920;
mod e2e_mysql_reported_values_920;
mod e2e_mysql_row_order_920;
mod e2e_mysql_session_reads_restart_920;
mod e2e_mysql_show_create_table_other_db_920;
mod e2e_mysql_show_tables_920;
mod e2e_mysql_show_tables_list_920;
mod e2e_mysql_skipped_index_replays_920;
mod e2e_mysql_sql_select_limit_920;
mod e2e_mysql_statement_rollback_920;
mod e2e_mysql_table_maintenance_920;
mod e2e_mysql_temporal_compare_and_cast_920;
mod e2e_mysql_temporal_declaration_precision_920;
mod e2e_mysql_text_key_920;
mod e2e_mysql_time_literal_fraction_920;
mod e2e_mysql_trigger_other_writers_920;
mod e2e_mysql_trigger_privilege_920;
mod e2e_mysql_trigger_restart_920;
mod e2e_mysql_truth_metadata_920;
mod e2e_mysql_unix_timestamp_edges_920;
mod e2e_mysql_update_failure_920;
mod e2e_mysql_variable_surfaces_v7411;
mod e2e_mysql_view_drop_920;
mod e2e_mysql_year_vs_string_expr_920;
mod e2e_mysql_zero_date_update_920;
mod e2e_mysql_zero_dates_pg_920;
mod e2e_mysql_zero_dates_pg_mode_920;
mod e2e_mysql_zerofill_reads_920;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args
)]
mod e2e_mysqlwire_admin;
mod e2e_mysqlwire_answers_920;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args
)]
mod e2e_mysqlwire_auth;
mod e2e_mysqlwire_binary_int_920;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args
)]
mod e2e_mysqlwire_binary_rows;
mod e2e_mysqlwire_binary_strings_920;
mod e2e_mysqlwire_binary_zerofill_920;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args
)]
mod e2e_mysqlwire_caching_sha2;
mod e2e_mysqlwire_clock_parts_920;
mod e2e_mysqlwire_column_meta_920;
mod e2e_mysqlwire_column_origins_920;
mod e2e_mysqlwire_cte_origins_920;
mod e2e_mysqlwire_database_names_920;
mod e2e_mysqlwire_dec_lengths_920;
mod e2e_mysqlwire_deferred_key_920;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args
)]
mod e2e_mysqlwire_deprecate_eof_round504;
mod e2e_mysqlwire_derived_meta_920;
mod e2e_mysqlwire_deviation_type_920;
mod e2e_mysqlwire_errno_round429;
mod e2e_mysqlwire_exponent_literal_920;
mod e2e_mysqlwire_fk_errors_920;
mod e2e_mysqlwire_from_dual_920;
mod e2e_mysqlwire_grouped_flags_920;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args
)]
mod e2e_mysqlwire_handshake;
mod e2e_mysqlwire_hex_conditions_920;
mod e2e_mysqlwire_hex_replay_920;
mod e2e_mysqlwire_hex_truth_920;
mod e2e_mysqlwire_ignore_920;
mod e2e_mysqlwire_int_lengths_920;
mod e2e_mysqlwire_is_unknown_920;
mod e2e_mysqlwire_isolation_920;
mod e2e_mysqlwire_math_domain_920;
mod e2e_mysqlwire_messages_v7400;
mod e2e_mysqlwire_number_reads_920;
mod e2e_mysqlwire_prepared_insert_width_920;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args
)]
mod e2e_mysqlwire_query;
mod e2e_mysqlwire_recursive_cte_920;
mod e2e_mysqlwire_returning_durability_round181;
mod e2e_mysqlwire_server_defaults_v7411;
mod e2e_mysqlwire_sleep_920;
mod e2e_mysqlwire_ssl;
mod e2e_mysqlwire_stmt;
mod e2e_mysqlwire_string_casts_920;
mod e2e_mysqlwire_string_reads_920;
mod e2e_mysqlwire_sum_type_920;
mod e2e_mysqlwire_text_aggregates_920;
mod e2e_mysqlwire_text_math_920;
mod e2e_mysqlwire_time_range_920;
mod e2e_mysqlwire_truncation_920;
mod e2e_mysqlwire_unary_plus_920;
mod e2e_mysqlwire_union_types_920;
mod e2e_mysqlwire_view_database_920;
mod e2e_mysqlwire_window_types_920;
mod e2e_mysqlwire_zero_dates_920;
mod e2e_name_arrays_920;
mod e2e_named_composite_collation_920;
mod e2e_native_error_text_920;
mod e2e_native_pg_sleep_920;
mod e2e_native_savepoint_rows_920;
mod e2e_native_sections_920;
mod e2e_native_sessions_920;
mod e2e_native_writing_call_920;
mod e2e_negated_regex_920;
mod e2e_negative_constant_deparse_920;
mod e2e_nested_call_names_920;
mod e2e_nested_exception_920;
mod e2e_nested_outer_refs_920;
mod e2e_nested_reads_920;
mod e2e_nested_with_write_920;
mod e2e_nested_writing_call_920;
mod e2e_network_bit_arrays_920;
mod e2e_nextval_in_defaults_920;
mod e2e_nextval_order_920;
mod e2e_no_creation_schema_errors_920;
mod e2e_not_null_detail_round117;
mod e2e_not_null_no_inherit_920;
mod e2e_notify_wire_round222;
mod e2e_nowal_returning_round182;
mod e2e_null_array_concat_920;
mod e2e_numeric_array_casts_920;
mod e2e_numeric_arrays_920;
mod e2e_numeric_column_big_920;
mod e2e_numeric_equal_group_keys_920;
mod e2e_numeric_promotion_deparse_920;
mod e2e_numeric_specials_920;
mod e2e_object_address_920;
mod e2e_observability;
mod e2e_off_path_names_920;
mod e2e_oid_and_json_casts_920;
mod e2e_oid_array_checkpoint_920;
mod e2e_oid_comparison_900;
mod e2e_oid_numbering_920;
mod e2e_oid_text_arithmetic_920;
mod e2e_on_conflict_deferrable_920;
mod e2e_on_conflict_row_by_row_920;
mod e2e_open_mode_roles_920;
mod e2e_operator_conversions_920;
mod e2e_operator_functions_920;
mod e2e_operator_operand_types_920;
mod e2e_operator_path_priority_920;
mod e2e_operator_position_920;
mod e2e_operator_refusal_920;
mod e2e_operator_resolution_920;
mod e2e_operator_rung_920;
mod e2e_order_by_output_name_920;
mod e2e_order_by_subquery_item_920;
mod e2e_outer_aggregate_920;
mod e2e_outer_aggregate_from_920;
mod e2e_outer_whole_row_920;
mod e2e_overlaps_mixed_ends_920;
mod e2e_owner_checks_920;
mod e2e_panel_collation_v7395;
mod e2e_parallel_freezer;
mod e2e_parameter_privileges_920;
mod e2e_parse_analysis_wire_v7411;
mod e2e_parse_in_open_tx_920;
mod e2e_parse_type_path_920;
mod e2e_partition_write_nonpublic_schema_920;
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
mod e2e_pg_config_920;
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
mod e2e_pg_sleep_contexts_920;
mod e2e_pg_tx_visibility_round84;
mod e2e_pg_typeof_user_calls_920;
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
mod e2e_pgwire_answers_920;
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
mod e2e_plpgsql_any_statement_920;
mod e2e_plpgsql_assignment_types_920;
mod e2e_plpgsql_body_lex_error_920;
mod e2e_plpgsql_case_920;
mod e2e_plpgsql_constant_920;
mod e2e_plpgsql_cursors_920;
mod e2e_plpgsql_declare_collate_920;
mod e2e_plpgsql_declare_context_920;
mod e2e_plpgsql_do_variables_920;
mod e2e_plpgsql_expression_context_920;
mod e2e_plpgsql_for_920;
mod e2e_plpgsql_foreach_920;
mod e2e_plpgsql_foreach_targets_920;
mod e2e_plpgsql_found_920;
mod e2e_plpgsql_fresh_subqueries_920;
mod e2e_plpgsql_get_diagnostics_920;
mod e2e_plpgsql_index_keys_920;
mod e2e_plpgsql_internal_query_920;
mod e2e_plpgsql_into_forms_920;
mod e2e_plpgsql_jumps_920;
mod e2e_plpgsql_known_variables_920;
mod e2e_plpgsql_label_variables_920;
mod e2e_plpgsql_local_types_920;
mod e2e_plpgsql_locals_920;
mod e2e_plpgsql_loop_cancel_920;
mod e2e_plpgsql_out_params_920;
mod e2e_plpgsql_query_errors_920;
mod e2e_plpgsql_record_fields_920;
mod e2e_plpgsql_record_targets_920;
mod e2e_plpgsql_record_value_920;
mod e2e_plpgsql_reg_name_query_920;
mod e2e_plpgsql_return_cast_920;
mod e2e_plpgsql_return_next_out_920;
mod e2e_plpgsql_routine_frames_920;
mod e2e_plpgsql_sequence_refusals_920;
mod e2e_plpgsql_stacked_fields_920;
mod e2e_plpgsql_statement_context_920;
mod e2e_plpgsql_table_rowtype_920;
mod e2e_plpgsql_user_calls_920;
mod e2e_plpgsql_user_type_casts_920;
mod e2e_plpgsql_variable_conflict_920;
mod e2e_point_distance_order_920;
mod e2e_position_client_920;
mod e2e_position_followers_920;
mod e2e_position_printed_920;
mod e2e_position_upgrade_920;
mod e2e_posix_time_zones_920;
mod e2e_postgresql_zero_dates_replay_920;
mod e2e_postgresql_zero_matviews_920;
mod e2e_postgresql_zero_records_920;
mod e2e_predefined_data_roles_920;
#[allow(clippy::uninlined_format_args)]
mod e2e_prefetch;
mod e2e_prepared_namespace_920;
mod e2e_prepared_statements_920;
mod e2e_prepared_wal_durability;
mod e2e_prevent_in_transaction_round794;
mod e2e_privilege_function_roles_920;
mod e2e_proargdefaults_920;
mod e2e_proc_out_args_920;
mod e2e_procedure_out_params_920;
mod e2e_procedures_920;
mod e2e_public_off_path_920;
mod e2e_public_shadowed_dml_920;
mod e2e_public_shadowed_parent_920;
mod e2e_publication_ddl;
mod e2e_publication_extension_owners_920;
mod e2e_publication_members_920;
mod e2e_qualified_column_types_920;
mod e2e_query;
mod e2e_query_budget;
mod e2e_query_bytes_message_920;
mod e2e_query_cancel;
mod e2e_query_ns_budget;
mod e2e_quoted_type_names_920;
mod e2e_raise_object_fields_920;
mod e2e_raise_unit_separator_920;
mod e2e_range_arrays_920;
mod e2e_range_bound_type_r124;
mod e2e_range_input_920;
mod e2e_range_partitions_multicolumn_920;
mod e2e_range_pruning_key_types_920;
mod e2e_range_type_catalog_920;
mod e2e_range_type_identity_920;
mod e2e_rbac;
mod e2e_read_section_errors_920;
mod e2e_reads_that_write_920;
mod e2e_record_arrays_920;
mod e2e_record_compare_920;
mod e2e_record_describe_920;
mod e2e_record_distinct_920;
mod e2e_record_expand_wire_920;
mod e2e_record_fn_column_defs_920;
mod e2e_record_sort_threads_920;
mod e2e_record_types_920;
mod e2e_record_unnest_describe_920;
#[allow(clippy::doc_markdown, clippy::uninlined_format_args)]
mod e2e_recursive_cte;
mod e2e_recursive_refusals_920;
mod e2e_reg_array_mixed_920;
mod e2e_reg_arrays_920;
mod e2e_reg_columns_920;
mod e2e_reg_input_caret_920;
mod e2e_reg_names_920;
mod e2e_reg_types_920;
mod e2e_regclass_2d_literal_920;
mod e2e_regclass_quoting_920;
mod e2e_regclass_regtype_cast_error_920;
mod e2e_regex_operands_920;
mod e2e_regex_quantifier_operand_920;
mod e2e_regexp_ascii_case_920;
mod e2e_regexp_empty_match_920;
mod e2e_regexp_flags_920;
mod e2e_regexp_unicode_case_920;
mod e2e_regproc_dotted_920;
mod e2e_regproc_names_920;
mod e2e_regtype_caret_920;
mod e2e_regtype_in_aggregates_920;
mod e2e_regtype_input_920;
mod e2e_regtype_visibility_920;
mod e2e_reindex_database_920;
mod e2e_rel_estimates_920;
mod e2e_relation_column_lists_wire_920;
mod e2e_relation_name_text_920;
mod e2e_relative_dates_920;
mod e2e_repeated_key_column_920;
mod e2e_replay_collation_ddl_920;
mod e2e_replay_default_collate_920;
mod e2e_replay_older_column_refusals_920;
mod e2e_replay_older_operand_refusals_920;
mod e2e_replay_older_public_view_writes_920;
mod e2e_replay_older_release_derived_star_920;
mod e2e_replay_older_release_log_920;
mod e2e_replay_older_release_log_920_lateral;
mod e2e_replay_older_release_zero_dates_920;
#[allow(clippy::uninlined_format_args, unsafe_code)]
mod e2e_replay_only;
mod e2e_replay_precision_upgrade_920;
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
mod e2e_replication_filter;
mod e2e_restore_drill;
mod e2e_returning_call_locks_920;
mod e2e_returning_command_tag_round131;
mod e2e_returning_old_new_920;
mod e2e_returning_source_columns_920;
mod e2e_returning_source_star_920;
mod e2e_returning_system_columns_920;
mod e2e_retype_precision_920;
mod e2e_rls_authenticated_round830;
mod e2e_role_admin_920;
mod e2e_role_attributes_920;
mod e2e_role_flags_920;
mod e2e_role_oids_920;
mod e2e_role_rename_920;
mod e2e_role_tx_round828;
mod e2e_roles_without_tier_920;
mod e2e_rollback_beside_reads_920;
mod e2e_root_operators_920;
mod e2e_routine_body_forms_920;
mod e2e_routine_body_kind_920;
mod e2e_routine_commit_920;
mod e2e_routine_defaults_920;
mod e2e_routine_pseudo_types_920;
mod e2e_routine_settings_920;
mod e2e_routine_temp_checkpoint_920;
mod e2e_row_any_all_920;
mod e2e_row_comparison_node_920;
mod e2e_row_expansion_920;
mod e2e_row_locks_round297;
mod e2e_row_redo_920;
mod e2e_row_star_920;
mod e2e_row_star_in_array_subquery_920;
mod e2e_row_type_array_null_concat_920;
mod e2e_row_types_920;
mod e2e_rows_from_beside_920;
mod e2e_rows_from_named_like_a_table_920;
mod e2e_rows_from_view_920;
mod e2e_rule_command_once_920;
mod e2e_rule_commands_on_the_wire_920;
mod e2e_rule_firing_920;
mod e2e_rule_instead_nothing_also_920;
mod e2e_rule_joined_sources_920;
mod e2e_rule_qualified_sources_920;
mod e2e_rule_recursion_920;
mod e2e_rule_select_rows_920;
mod e2e_savepoint_merge_base_920;
mod e2e_savepoint_rows_crash_920;
mod e2e_scalar_fn_in_from_920;
mod e2e_schema_catalog_surfaces_901;
mod e2e_schema_rename_920;
mod e2e_script_begin_920;
mod e2e_script_syntax_920;
mod e2e_search_path_920;
mod e2e_segment_forward;
mod e2e_select_write_undo_920;
mod e2e_seq_default_order_920;
mod e2e_seq_draws_through_calls_920;
mod e2e_seq_scan_counts_920;
mod e2e_sequence_bound_names_920;
mod e2e_sequence_draws_kept_920;
mod e2e_sequence_rename_draws_920;
mod e2e_sequence_rename_in_body_920;
mod e2e_sequence_restart_920;
mod e2e_serial_currval_schema_920;
mod e2e_serial_sequence_rename_920;
mod e2e_series_in_zone_920;
mod e2e_server_settings_920;
mod e2e_server_tz_env_920;
mod e2e_session_per_thread_920;
mod e2e_session_replication_role_920;
mod e2e_session_sync_commit_round172;
mod e2e_session_zone_calls_920;
mod e2e_session_zone_render_920;
mod e2e_set_default_sequence_920;
mod e2e_set_limit_over_the_wire_900;
mod e2e_set_list_values_920;
mod e2e_set_op_position_920;
mod e2e_set_schema_920;
mod e2e_set_schema_temp_920;
mod e2e_setof_row_type_920;
mod e2e_setop_orderby_wire_round233;
mod e2e_settings_read_920;
mod e2e_shadowed_table_keys_920;
mod e2e_shadowed_table_keys_replay_920;
mod e2e_shadowed_update_pairs_920;
mod e2e_shaped_assignment_920;
mod e2e_shared_comments_920;
mod e2e_show_isolation_round118;
mod e2e_shutdown_tells_904;
mod e2e_sibling_typmods_920;
mod e2e_signal_backend_privileges_920;
#[allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::uninlined_format_args,
    unused_mut,
    unused_variables
)]
mod e2e_signature_builtin_types_920;
mod e2e_signature_user_types_920;
mod e2e_similar_to_deparse_920;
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
mod e2e_spg_statistic;
mod e2e_sq8;
mod e2e_sql_fn_args_920;
mod e2e_sql_fn_reg_constants_920;
mod e2e_sql_fn_result_type_920;
mod e2e_sql_function_params_920;
mod e2e_sql_function_writes_920;
mod e2e_sql_syntax_calls_920;
mod e2e_sql_value_functions_920;
mod e2e_sqljson_column_names_920;
mod e2e_sqljson_default_position_920;
mod e2e_srf_alias_value_920;
mod e2e_srf_over_each_920;
mod e2e_ssi_write_skew_other_db_920;
mod e2e_ssi_write_skew_round832;
mod e2e_startup_settings_920;
mod e2e_stat_query_sees_prepared_910;
mod e2e_stat_text_privacy_920;
mod e2e_statement_clock_900;
mod e2e_statement_tables_920;
mod e2e_statement_timeout;
mod e2e_statement_timeout_body_920;
mod e2e_statistics_920;
mod e2e_stored_call_binds_shadowing_920;
mod e2e_stored_collations_920;
mod e2e_stored_expr_rename_920;
mod e2e_streamed_error_runs_once_920;
mod e2e_string_column_oids_920;
#[allow(clippy::doc_markdown, clippy::uninlined_format_args)]
mod e2e_subqueries;
mod e2e_subquery_columns_920;
mod e2e_subquery_operand_types_920;
mod e2e_subquery_quoted_names_920;
mod e2e_subquery_ungrouped_920;
mod e2e_subquery_value_types_920;
#[allow(unused_mut, unused_variables, clippy::uninlined_format_args)]
mod e2e_subscription;
mod e2e_subscription_copy_data_refused_920;
mod e2e_subscription_in_transaction_920;
mod e2e_subscription_initial_sync_920;
mod e2e_subscription_options_920;
mod e2e_subscription_partitions_920;
mod e2e_subscription_pgwire_920;
mod e2e_subscription_rename_920;
mod e2e_sum_avg_position_920;
mod e2e_superuser_only_settings_920;
mod e2e_system_columns_in_joins_920;
mod e2e_table_locks_920;
mod e2e_table_locks_of_blocks_920;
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
mod e2e_tablespace_location_920;
mod e2e_temp_leads_path_920;
mod e2e_temp_namespaces_920;
mod e2e_temp_on_path_920;
mod e2e_temp_rename_920;
mod e2e_temp_schema_and_acl_arrays_920;
mod e2e_tempstore_round786;
mod e2e_three_part_references_920;
mod e2e_time_interval_precision_920;
mod e2e_time_range_ends_920;
mod e2e_time_range_eras_920;
mod e2e_timeouts;
mod e2e_timestamp_column_precision_920;
mod e2e_timestamptz_in_row_920;
mod e2e_timestamptz_mixed_920;
mod e2e_timestamptz_seek_920;
mod e2e_timestamptz_text_920;
mod e2e_to_char_format_sqlstate_920;
mod e2e_toast_namespace_920;
mod e2e_tombstones_across_checkpoint_920;
mod e2e_transition_tables_920;
mod e2e_trigger_changed_target_row_920;
mod e2e_trigger_changes_written_row_920;
mod e2e_trigger_depth_920;
mod e2e_trigger_errors_920;
mod e2e_trigger_function_identity_920;
mod e2e_trigger_notice_order_920;
mod e2e_trigger_queries_920;
mod e2e_trigger_row_keys_920;
mod e2e_trigger_row_waits_920;
mod e2e_trigger_upgrade_920;
mod e2e_trigger_when_920;
mod e2e_trigger_when_functions_920;
mod e2e_ts_blank_tokens_920;
mod e2e_ts_config_binding_920;
mod e2e_ts_configs_920;
mod e2e_ts_dictionaries_920;
mod e2e_ts_headline_maxwords_920;
mod e2e_ts_hyphen_numbers_920;
mod e2e_ts_rewrite_order_920;
mod e2e_tstz_field_exits_920;
mod e2e_tsvector_concat_unknown_920;
mod e2e_tsvector_weights_stored_920;
#[allow(unused_mut, unused_variables)]
mod e2e_two_tier_server;
#[allow(unused_mut, unused_variables)]
mod e2e_tx;
mod e2e_tx_control_920;
mod e2e_tx_single_fsync_round177;
mod e2e_tx_statistics_920;
mod e2e_type_acls_920;
mod e2e_type_bound_before_default_920;
mod e2e_type_casts_on_read_920;
mod e2e_type_drop_readers_920;
mod e2e_type_layout_920;
mod e2e_type_path_order_920;
mod e2e_type_precision_920;
mod e2e_type_rows_920;
mod e2e_typed_literal_precision_920;
mod e2e_tz_abbrevs_zone_920;
mod e2e_uncorrelated_once_920;
mod e2e_undefined_collation_920;
mod e2e_ungrouped_caret_920;
mod e2e_uninstalled_calls_920;
mod e2e_unique_build_duplicate_920;
mod e2e_unique_index_existing_rows_920;
mod e2e_unknown_column_empty_v7392;
mod e2e_unknown_literal_calls_920;
mod e2e_unnamed_database_first_write_920;
mod e2e_unnamed_keys_920;
mod e2e_unnest_null_array_type_920;
mod e2e_unnest_oid_array_type_920;
mod e2e_unnest_user_types_920;
mod e2e_unread_output_type_errors_920;
mod e2e_untyped_operand_920;
mod e2e_untyped_siblings_920;
#[allow(clippy::doc_markdown, clippy::uninlined_format_args)]
mod e2e_update_delete;
mod e2e_update_of_920;
mod e2e_update_set_columns_920;
mod e2e_upsert_update_checks_920;
mod e2e_user_aggregate_overloads_920;
mod e2e_user_aggregates_920;
mod e2e_user_casts_920;
mod e2e_user_collation_suffix_920;
mod e2e_user_fn_in_select_920;
mod e2e_user_function_before_pg_catalog_920;
mod e2e_user_function_over_builtin_920;
mod e2e_user_operators_920;
mod e2e_user_range_types_920;
mod e2e_user_srf_overloads_920;
mod e2e_user_srf_with_aggregate_920;
mod e2e_user_type_defaults_920;
mod e2e_user_type_overloads_920;
mod e2e_user_type_params_920;
mod e2e_user_type_wire_920;
mod e2e_user_variadic_920;
mod e2e_using_join_star_920;
mod e2e_utility_wire_shape_v7411;
mod e2e_value_distinct_920;
mod e2e_values_as_text_920;
mod e2e_values_function_calls_920;
mod e2e_values_session_zone_920;
mod e2e_values_xid_oid_aggregates_920;
mod e2e_varchar_array_concat_920;
mod e2e_varchar_arrays_920;
mod e2e_variadic_builtin_overload_920;
mod e2e_variadic_types_920;
mod e2e_vector;
mod e2e_vector_functions_920;
mod e2e_vector_order_920;
mod e2e_vector_sums_920;
mod e2e_view_acls_920;
mod e2e_view_collations_920;
mod e2e_view_column_grants_920;
mod e2e_view_defaults_920;
mod e2e_view_not_updatable_reasons_920;
mod e2e_view_operator_binding_920;
mod e2e_view_reads_as_owner_920;
mod e2e_view_rename_column_920;
mod e2e_view_replace_owner_920;
mod e2e_view_return_rules_920;
mod e2e_view_routine_binding_920;
mod e2e_view_star_920;
mod e2e_view_stored_text_920;
mod e2e_view_type_usage_920;
mod e2e_view_writes_commit_920;
mod e2e_viewdef_call_literals_920;
mod e2e_viewdef_cast_types_920;
mod e2e_viewdef_domain_columns_920;
mod e2e_viewdef_implicit_casts_920;
mod e2e_viewdef_literal_casts_920;
mod e2e_viewdef_output_names_920;
mod e2e_viewdef_quoting_920;
mod e2e_viewdef_row_limits_920;
mod e2e_viewdef_set_operations_920;
mod e2e_viewdef_set_ops_920;
mod e2e_viewdef_single_relation_920;
mod e2e_viewdef_without_from_920;
mod e2e_violation_fields_920;
mod e2e_void_function_value_920;
mod e2e_void_return_920;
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
mod e2e_wal_quarantine_visible_920;
mod e2e_wal_sessions_920;
#[allow(clippy::uninlined_format_args, unsafe_code)]
mod e2e_wal_tee;
mod e2e_wbuf_flush_round798;
mod e2e_whole_row_calls_920;
mod e2e_wildcard_order_positions_920;
#[allow(clippy::doc_markdown, clippy::uninlined_format_args)]
mod e2e_window;
#[allow(clippy::doc_markdown, clippy::float_cmp, clippy::uninlined_format_args)]
mod e2e_window_ext;
#[allow(clippy::doc_markdown, clippy::float_cmp, clippy::uninlined_format_args)]
mod e2e_window_frames;
mod e2e_window_grouping_920;
mod e2e_window_sqlstate_wire_round230;
mod e2e_writing_call_after_cte_920;
mod e2e_writing_call_ctes_920;
mod e2e_writing_call_logged_920;
mod e2e_writing_call_union_920;
mod e2e_writing_calls_dml_920;
mod e2e_writing_calls_joined_920;
mod e2e_writing_calls_per_row_920;
mod e2e_writing_calls_returning_920;
mod e2e_writing_function_calls_920;
mod e2e_writing_function_in_from_920;
mod e2e_writing_set_in_from_920;
mod e2e_written_public_920;
mod e2e_wrong_arity_types_920;
mod e2e_xact_table_stats_920;
mod e2e_xml_input_920;
mod e2e_xml_syntax_920;
mod e2e_xmltable_920;
mod e2e_zone_name_position_920;
mod e2e_zone_shift_range_920;
#[path = "../../src/tempstore.rs"]
mod tempstore_shim;
mod tls_client;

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
mod e2e_array_order_920;
mod e2e_autocommit_row_locks_903;
mod e2e_catalog_reads_920;
mod e2e_compatibility_diagnostics_920;
mod e2e_connection_limits_904;
mod e2e_control_functions_920;
mod e2e_copy_903;
mod e2e_database_rename_920;
mod e2e_database_table_stats_920;
mod e2e_empty_name_temp_tablespace_920;
mod e2e_extension_schema_920;
mod e2e_extension_type_rows_920;
mod e2e_function_moves_920;
mod e2e_generated_add_column_920;
mod e2e_generated_dump_920;
mod e2e_information_schema_class_920;
mod e2e_merge_pipeline_903;
mod e2e_notice_fields_920;
mod e2e_notice_order_wire_920;
mod e2e_notice_sqlstate_920;
mod e2e_observability_904;
mod e2e_overloaded_set_functions_920;
mod e2e_owned_by_920;
mod e2e_qualified_builtin_type_names_920;
mod e2e_qualified_table_refs_920;
mod e2e_reassign_acls_920;
mod e2e_reg_array_columns_920;
mod e2e_relation_names_in_errors_920;
mod e2e_reserved_role_names_920;
mod e2e_rls_owner_920;
mod e2e_row_star_names_920;
mod e2e_row_type_oids_920;
mod e2e_schema_dump_920;
mod e2e_schema_rename_bodies_920;
mod e2e_schema_rename_expressions_920;
mod e2e_schema_rename_objects_920;
mod e2e_schema_rename_with_queries_920;
mod e2e_schema_usage_920;
mod e2e_scram_client;
mod e2e_search_path_user_920;
mod e2e_sequence_restart_undone_920;
mod e2e_session_authorization_920;
mod e2e_set_default_nextval_920;
mod e2e_shared_serials_920;
mod e2e_statement_atomicity_903;
mod e2e_statement_run_again_920;
mod e2e_statistics_ext_920;
mod e2e_table_not_null_names_920;
mod e2e_table_rename_refs_920;
mod e2e_table_row_type_casts_920;
mod e2e_table_row_type_columns_920;
mod e2e_table_set_schema_920;
mod e2e_text_3d_literal_920;
mod e2e_text_jsonb_concat_920;
mod e2e_text_key_writes_903;
mod e2e_type_attributes_920;
mod e2e_user_type_arrays_920;
mod e2e_vacuum_keeps_snapshot_920;
mod e2e_vacuum_lists_920;
mod e2e_values_describe_920;
mod e2e_vector_arith_920;
mod e2e_vector_text_920;
mod e2e_view_nested_set_ops_920;
mod e2e_volatile_inputs_survive_restart_904;
mod e2e_wal_functions_wire_920;
#[test]
fn scratch_names_never_repeat_within_a_clock_tick() {
    let names: Vec<u128> = (0..10_000).map(|_| common::unique_nanos()).collect();
    assert!(names.windows(2).all(|w| w[0] < w[1]));
}
mod e2e_database_names_920;
