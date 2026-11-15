//! Every built-in name the function dispatch matches, numbered, so the
//! dispatch is a `match` on an integer: a `match` on the name compiles to
//! a comparison against each arm of the same length in turn.
//!
//! Each constant is named as the function it stands for, so an arm reads
//! as the SQL it answers (`ids::lower | ids::lcase`).
#![allow(non_upper_case_globals)]

macro_rules! ids {
    ($($c:ident $(= $n:literal)?)*) => {
        // one variant per name only to number them in this order
        #[allow(non_camel_case_types)]
        #[repr(u16)]
        enum Id { $($c,)* }
        $(pub(crate) const $c: u16 = Id::$c as u16;)*
        /// Each name and its number, in name order.
        pub(super) static NAMES: &[(&str, u16)] = &[$((ids!(@name $c $($n)?), $c),)*];
    };
    (@name $c:ident $n:literal) => { $n };
    (@name $c:ident) => { stringify!($c) };
}

/// The number of no built-in in the dispatch.
pub(crate) const NONE: u16 = u16::MAX;

/// The number of built-in `name`, given in lowercase, or [`NONE`].
pub(crate) fn of(name: &str) -> u16 {
    crate::bump_counter!(crate::cost_counters::BUILTIN_NAME_LOOKUPS);
    // hashed: a binary search compares about eleven names, which cost as
    // much as the string match this numbering replaced
    static BY_NAME: spin::Once<hashbrown::HashMap<&'static str, u16>> = spin::Once::new();
    let by_name = BY_NAME.call_once(|| NAMES.iter().copied().collect());
    by_name.get(name).copied().unwrap_or(NONE)
}

ids! {
    __array_assign __array_assign_slice __currval_draw __json_array_text __lastval_draw __nextval_draw
    __setval_draw __similar_to __spg_session_var __spg_user_var __substring_similar __tsm_fract
    __xmlparse _pg_char_max_length _pg_char_octet_length _pg_datetime_precision _pg_expandarray
    _pg_index_position _pg_interval_type _pg_numeric_precision _pg_numeric_scale _pg_truetypid
    _pg_truetypmod abbrev abs acldefault acos acosd acosh adddate addtime age akeys amvalidate
    any_value area armor array_append array_cat array_dims array_fill array_length array_lower
    array_ndims array_position array_positions array_prepend array_remove array_replace
    array_reverse array_sample array_shuffle array_sort array_to_json array_to_string
    array_to_tsvector array_upper ascii asin asind asinh atan atan2 atan2d atand atanh avals
    benchmark bin binary_upgrade_create_empty_extension binary_upgrade_set_missing_value
    binary_upgrade_set_next_array_pg_type_oid binary_upgrade_set_next_heap_pg_class_oid
    binary_upgrade_set_next_index_pg_class_oid binary_upgrade_set_next_pg_authid_oid
    binary_upgrade_set_next_pg_enum_oid binary_upgrade_set_next_pg_type_oid
    binary_upgrade_set_next_toast_pg_class_oid binary_upgrade_set_record_init_privs bit_count
    bit_length bound_box r#box = "box" bpchar_larger bpchar_smaller brin_desummarize_range
    brin_metapage_info brin_page_items brin_page_type brin_revmap_data brin_summarize_new_values
    brin_summarize_range broadcast bt_index_check bt_metap bt_multi_page_stats bt_page_items
    bt_page_stats btrim bytea_and bytea_larger bytea_or bytea_smaller bytea_xor byteacat
    byteaxor cardinality casefold cash_words cashlarger cashsmaller cbrt ceil ceiling center
    char char_length character_length charset chr circle coalesce col_description collation
    concat concat_ws connection_id conv convert convert_from convert_to convert_tz cos cosd cosh
    cot cotd crc32 crc32c crypt current_catalog current_database current_query current_role
    current_schema current_schemas current_setting current_user currval cursor_to_xml
    cursor_to_xmlschema database database_to_xml database_to_xml_and_xmlschema
    database_to_xmlschema date_add date_bin date_format date_larger date_part date_smaller
    date_sub date_subtract date_trunc datediff datemultirange daterange day dayname dayofmonth
    dayofweek dayofyear dearmor decode defined degrees delete diagonal diameter difference
    digest div elt encode ends_with enum_first enum_last enum_range enum_range_between erf erfc
    error_on_null exist exp export_set extension_version factorial family field find_in_set
    float4larger float4smaller float8larger float8smaller floor format format_type found_rows
    from_base64 from_days from_unixtime fsm_page_contents gcd gen_random_bytes gen_random_uuid
    gen_salt gen_uuid_v7 generate_subscripts get_bit get_byte get_current_ts_config get_format
    get_raw_page getdatabaseencoding gin_clean_pending_list gin_cmp_tslexeme gin_compare_jsonb
    gin_leafpage_items gin_metapage_info gin_page_opaque_info gist_page_items
    gist_page_items_bytea gist_page_opaque_info greatest halfvec_send has_any_column_privilege
    has_column_privilege has_database_privilege has_foreign_data_wrapper_privilege
    has_function_privilege has_language_privilege has_largeobject_privilege
    has_parameter_privilege has_schema_privilege has_sequence_privilege has_server_privilege
    has_table_privilege has_tablespace_privilege has_type_privilege hash_bitmap_info
    hash_metapage_info hash_page_items hash_page_stats hash_page_type hashbytea hashint2
    hashint4 hashint8 hashtext heap_page_item_attrs heap_page_items heap_tuple_infomask_flags
    height hex hmac host hostmask hour hstore hstore_send hstore_to_array hstore_to_json
    hstore_to_json_loose hstore_to_jsonb hstore_to_jsonb_loose hstore_to_matrix
    icu_unicode_version r#if = "if" ifnull inet6_aton inet6_ntoa inet_aton inet_client_addr
    inet_client_port inet_merge inet_ntoa inet_same_family inet_server_addr inet_server_port
    initcap insert instr int2larger int2smaller int4larger int4multirange int4range int4smaller
    int8dec int8inc int8larger int8multirange int8range int8smaller interval interval_larger
    interval_smaller is_ipv4 is_ipv6 is_normalized is_uuid isclosed isdefined isempty isexists
    isfinite ishorizontal isnull isopen isparallel isperp isvertical json_array
    json_array_append json_array_element json_array_element_text json_array_elements
    json_array_elements_text json_array_insert json_array_length json_build_array
    json_build_object json_concat json_contains json_contains_path json_delete json_delete_path
    json_depth json_extract json_extract_path json_extract_path_text json_insert json_keys
    json_length json_merge json_merge_patch json_merge_preserve json_object json_object_field
    json_object_field_text json_object_keys json_overlaps json_path_exists json_path_match
    json_path_query json_path_query_array json_path_query_first json_pretty json_quote
    json_remove json_replace json_scalar json_search json_serialize json_set json_storage_size
    json_strip_nulls json_to_tsvector json_type json_typeof json_unquote json_valid json_value
    jsonb_array_element jsonb_array_element_text jsonb_array_elements jsonb_array_elements_text
    jsonb_array_length jsonb_build_array jsonb_build_object jsonb_concat jsonb_contained
    jsonb_contains jsonb_delete jsonb_delete_path jsonb_exists jsonb_exists_all jsonb_exists_any
    jsonb_extract_path jsonb_extract_path_text jsonb_insert jsonb_object jsonb_object_field
    jsonb_object_field_text jsonb_object_keys jsonb_path_exists jsonb_path_exists_tz
    jsonb_path_match jsonb_path_match_tz jsonb_path_query jsonb_path_query_array
    jsonb_path_query_array_tz jsonb_path_query_first jsonb_path_query_first_tz jsonb_path_query_tz
    jsonb_pretty jsonb_set
    jsonb_set_lax jsonb_strip_nulls jsonb_to_tsvector jsonb_typeof justify_days justify_hours
    justify_interval last_day last_insert_id lastval lcase lcm least left length levenshtein
    levenshtein_less_equal like_escape line ln load_file locate log log10 log2 lower lower_inc
    lower_inf lpad lseg ltrim macaddr8_set7bit make_date make_interval make_set make_time
    make_timestamp make_timestamptz makeaclitem makedate maketime masklen md5 microsecond mid
    min_scale minute r#mod = "mod" month monthname multirange mxid_age name_const nameconcatoid
    netmask network network_larger network_smaller nextval normalize npoints nullif num_nonnulls
    num_nulls numeric_div_trunc numeric_exp numeric_larger numeric_ln numeric_log
    numeric_smaller numeric_sqrt nummultirange numnode numrange obj_description oct octet_length
    oidlarger oidsmaller ord overlaps overlay page_checksum page_header parse_ident pclose
    period_add period_diff pg_advisory_lock pg_advisory_lock_shared pg_advisory_unlock
    pg_advisory_unlock_all pg_advisory_unlock_shared pg_advisory_xact_lock
    pg_advisory_xact_lock_shared pg_available_extension_versions pg_available_extensions
    pg_backend_memory_contexts pg_backend_pid pg_backend_start_time pg_backup_label
    pg_backup_labels pg_backup_start pg_backup_stop pg_basetype pg_blocking_pids
    pg_buffercache_evict pg_buffercache_summary pg_buffercache_usage_counts pg_bytes_pretty
    pg_cancel_backend pg_char_to_encoding pg_client_encoding pg_collation_actual_version
    pg_collation_for pg_collation_is_visible pg_column_compression pg_column_is_updatable
    pg_column_size pg_column_summary pg_conf_load_time pg_config_env pg_conversion_is_visible
    pg_copy_logical_replication_slot pg_copy_physical_replication_slot pg_create_restore_point
    pg_current_edition pg_current_logfile pg_current_query pg_current_snapshot
    pg_current_wal_flush_lsn pg_current_wal_insert_lsn pg_current_wal_lsn pg_current_xact_id
    pg_current_xact_id_if_assigned pg_database_collation_actual_version pg_database_size
    pg_describe_object pg_encoding_max_length pg_encoding_to_char pg_event_trigger_ddl_commands
    pg_event_trigger_dropped_objects pg_event_trigger_table_rewrite_oid
    pg_event_trigger_table_rewrite_reason pg_export_snapshot pg_extension_check_version
    pg_extension_config_dump pg_extension_update_paths pg_filenode_relation
    pg_function_is_visible pg_get_backend_memory_contexts pg_get_constraintdef pg_get_expr
    pg_get_function_arguments pg_get_function_identity_arguments pg_get_function_result
    pg_get_function_sqlbody pg_get_functiondef pg_get_indexdef pg_get_multixact_members
    pg_get_object_address pg_get_partition_constraintdef pg_get_partkeydef
    pg_get_publication_tables
    pg_get_replica_identity_index pg_get_ruledef pg_get_serial_sequence pg_get_shmem_allocations
    pg_get_statisticsobjdef pg_get_statisticsobjdef_columns pg_get_triggerdef pg_get_userbyid
    pg_get_viewdef pg_get_wait_event_name pg_get_wait_event_type pg_get_wal_replay_pause_state
    pg_has_role pg_ident_file_mappings pg_identify_object pg_identify_object_as_address
    pg_import_system_collations pg_index_column_has_property pg_index_has_property
    pg_indexam_has_property pg_indexes_size pg_input_error_info pg_input_error_message
    pg_input_is_valid pg_is_in_backup pg_is_in_recovery pg_is_json pg_is_other_temp_schema
    pg_is_wal_replay_paused pg_isolation_test_session_is_blocked pg_jit_available
    pg_last_committed_xact pg_last_wal_receive_lsn pg_last_wal_replay_lsn
    pg_last_xact_replay_timestamp pg_listening_channels pg_load_extension pg_lock_status
    pg_logical_emit_message pg_logical_slot_get_binary_changes pg_logical_slot_get_changes
    pg_logical_slot_peek_binary_changes pg_logical_slot_peek_changes pg_ls_archive_statusdir
    pg_ls_dir pg_ls_logdir pg_ls_tmpdir pg_ls_waldir pg_lsn_hash pg_lsn_larger pg_lsn_smaller
    pg_my_temp_schema pg_nextoid pg_notification_queue_usage pg_notify pg_object_size
    pg_opclass_is_visible pg_operator_is_visible pg_opfamily_is_visible pg_partition_ancestors
    pg_partition_root pg_postmaster_start_time pg_prewarm pg_promote pg_read_binary_file
    pg_read_file pg_relation_filenode pg_relation_filepath pg_relation_is_publishable
    pg_relation_is_updatable pg_relation_size pg_relation_size_pretty pg_reload_conf pg_relpages
    pg_replication_origin_advance pg_replication_origin_create pg_replication_origin_drop
    pg_replication_origin_oid pg_replication_origin_progress
    pg_replication_origin_session_is_setup pg_replication_origin_session_progress
    pg_replication_origin_session_reset pg_replication_origin_session_setup
    pg_replication_origin_xact_reset pg_replication_origin_xact_setup
    pg_replication_slot_advance pg_rotate_logfile pg_safe_snapshot_blocking_pids
    pg_sequence_last_value pg_sequence_parameters pg_show_replication_origin_status
    pg_size_bytes pg_size_pretty pg_sleep pg_sleep_for pg_sleep_until pg_snapshot_xip
    pg_snapshot_xmax pg_snapshot_xmin pg_start_backup pg_stat_clear_snapshot pg_stat_file
    pg_stat_force_next_flush pg_stat_get_activity pg_stat_get_activity_start_time
    pg_stat_get_analyze_count pg_stat_get_archiver_archived_count
    pg_stat_get_archiver_failed_count pg_stat_get_archiver_last_archived_time
    pg_stat_get_archiver_last_archived_wal pg_stat_get_archiver_last_failed_time
    pg_stat_get_archiver_last_failed_wal pg_stat_get_archiver_stat_reset_time
    pg_stat_get_autoanalyze_count pg_stat_get_autovacuum_count pg_stat_get_backend_activity
    pg_stat_get_backend_activity_start pg_stat_get_backend_activity_started_at
    pg_stat_get_backend_client_addr pg_stat_get_backend_client_port pg_stat_get_backend_dbid
    pg_stat_get_backend_idset pg_stat_get_backend_leader_pid pg_stat_get_backend_pid
    pg_stat_get_backend_pid_by_activity_start pg_stat_get_backend_query_start
    pg_stat_get_backend_role pg_stat_get_backend_start pg_stat_get_backend_subxact
    pg_stat_get_backend_userid pg_stat_get_backend_wait_event
    pg_stat_get_backend_wait_event_type pg_stat_get_backend_xact_start
    pg_stat_get_bgwriter_buf_written_checkpoints pg_stat_get_bgwriter_buf_written_clean
    pg_stat_get_bgwriter_maxwritten_clean pg_stat_get_bgwriter_requested_checkpoints
    pg_stat_get_bgwriter_stat_reset_time pg_stat_get_bgwriter_timed_checkpoints
    pg_stat_get_blocks_fetched pg_stat_get_blocks_hit pg_stat_get_buf_alloc
    pg_stat_get_buf_fsync_backend pg_stat_get_buf_written_backend
    pg_stat_get_checkpoint_sync_time pg_stat_get_checkpoint_write_time
    pg_stat_get_checkpointer_buffers_written pg_stat_get_checkpointer_num_requested
    pg_stat_get_checkpointer_num_timed pg_stat_get_checkpointer_restartpoints_performed
    pg_stat_get_checkpointer_restartpoints_requested
    pg_stat_get_checkpointer_restartpoints_timed pg_stat_get_checkpointer_stat_reset_time
    pg_stat_get_checkpointer_sync_time pg_stat_get_checkpointer_write_time
    pg_stat_get_client_addr pg_stat_get_db_active_time pg_stat_get_db_blk_read_time
    pg_stat_get_db_blk_write_time pg_stat_get_db_blocks_fetched pg_stat_get_db_blocks_hit
    pg_stat_get_db_checksum_failures pg_stat_get_db_checksum_last_failure
    pg_stat_get_db_conflict_all pg_stat_get_db_conflict_bufferpin pg_stat_get_db_conflict_lock
    pg_stat_get_db_conflict_logicalslot pg_stat_get_db_conflict_snapshot
    pg_stat_get_db_conflict_startup_deadlock pg_stat_get_db_conflict_tablespace
    pg_stat_get_db_deadlocks pg_stat_get_db_idle_in_transaction_time pg_stat_get_db_numbackends
    pg_stat_get_db_session_time pg_stat_get_db_sessions pg_stat_get_db_sessions_abandoned
    pg_stat_get_db_sessions_fatal pg_stat_get_db_sessions_killed pg_stat_get_db_stat_reset_time
    pg_stat_get_db_temp_bytes pg_stat_get_db_temp_files pg_stat_get_db_tuples_deleted
    pg_stat_get_db_tuples_fetched pg_stat_get_db_tuples_inserted pg_stat_get_db_tuples_returned
    pg_stat_get_db_tuples_updated pg_stat_get_db_xact_commit pg_stat_get_db_xact_rollback
    pg_stat_get_dead_tuples pg_stat_get_function_calls pg_stat_get_function_self_time
    pg_stat_get_function_total_time pg_stat_get_idx_scan pg_stat_get_idx_tup_fetch
    pg_stat_get_idx_tup_read pg_stat_get_ins_since_vacuum pg_stat_get_io
    pg_stat_get_last_analyze_time pg_stat_get_last_autoanalyze_time
    pg_stat_get_last_autovacuum_time pg_stat_get_last_idx_scan pg_stat_get_last_scan
    pg_stat_get_last_vacuum_time pg_stat_get_lastidxscan pg_stat_get_lastscan
    pg_stat_get_live_tuples pg_stat_get_mod_since_analyze pg_stat_get_numscans
    pg_stat_get_progress_command pg_stat_get_progress_datid pg_stat_get_progress_info
    pg_stat_get_progress_info_start pg_stat_get_progress_pid pg_stat_get_progress_relid
    pg_stat_get_recovery_prefetch pg_stat_get_recovery_prefetch_reset_time
    pg_stat_get_replication_slot pg_stat_get_seq_scan pg_stat_get_seq_scan_pos
    pg_stat_get_seq_tup_read pg_stat_get_slru pg_stat_get_slru_blks_exists
    pg_stat_get_slru_blks_hit pg_stat_get_slru_blks_read pg_stat_get_slru_blks_written
    pg_stat_get_slru_blks_zeroed pg_stat_get_slru_flushes pg_stat_get_slru_stat_reset_time
    pg_stat_get_slru_truncates pg_stat_get_snapshot_timestamp
    pg_stat_get_stat_snapshot_timestamp pg_stat_get_subscription pg_stat_get_subscription_stats
    pg_stat_get_tid_scan_pos pg_stat_get_tuples_deleted pg_stat_get_tuples_fetched
    pg_stat_get_tuples_hot_updated pg_stat_get_tuples_inserted
    pg_stat_get_tuples_newpage_updated pg_stat_get_tuples_returned pg_stat_get_tuples_updated
    pg_stat_get_vacuum_count pg_stat_get_wal pg_stat_get_wal_buffers_full pg_stat_get_wal_bytes
    pg_stat_get_wal_fpi pg_stat_get_wal_receivers pg_stat_get_wal_records
    pg_stat_get_wal_senders pg_stat_get_wal_sync pg_stat_get_wal_sync_time pg_stat_get_wal_write
    pg_stat_get_wal_write_time pg_stat_get_xact_blocks_fetched pg_stat_get_xact_blocks_hit
    pg_stat_get_xact_function_calls pg_stat_get_xact_function_self_time
    pg_stat_get_xact_function_total_time pg_stat_get_xact_numscans
    pg_stat_get_xact_tuples_deleted pg_stat_get_xact_tuples_fetched
    pg_stat_get_xact_tuples_hot_updated pg_stat_get_xact_tuples_inserted
    pg_stat_get_xact_tuples_newpage_updated pg_stat_get_xact_tuples_returned
    pg_stat_get_xact_tuples_updated pg_stat_reset pg_stat_reset_replication_slot
    pg_stat_reset_shared pg_stat_reset_single_function_counters
    pg_stat_reset_single_table_counters pg_stat_reset_slru pg_stat_reset_subscription_stats
    pg_stat_statements pg_stat_statements_info pg_stat_statements_reset
    pg_stat_statements_reset_shared_memory_stats pg_statistics_obj_is_visible pg_stop_backup
    pg_switch_wal pg_table_is_visible pg_table_size pg_tablespace_databases
    pg_tablespace_location pg_terminate_backend pg_terminate_backend_with_timeout
    pg_total_relation_size pg_trigger_depth pg_try_advisory_lock pg_try_advisory_lock_shared
    pg_try_advisory_xact_lock pg_try_advisory_xact_lock_shared pg_ts_config_is_visible
    pg_ts_dict_is_visible pg_ts_parser_is_visible pg_ts_template_is_visible pg_type_is_visible
    pg_typeof pg_visible_in_snapshot pg_visible_in_snapshot_txid pg_wait_for_backend_termination
    pg_wal_lsn_diff pg_wal_replay_pause pg_wal_replay_resume pg_walfile_name
    pg_xact_commit_timestamp pg_xact_status pg_xlog_replay_pause pg_xlog_replay_resume
    pgp_key_id pgp_pub_decrypt pgp_pub_decrypt_bytea pgp_pub_encrypt pgp_pub_encrypt_bytea
    pgp_sym_decrypt pgp_sym_decrypt_bytea pgp_sym_encrypt pgp_sym_encrypt_bytea pgstatginindex
    pgstathashindex pgstatindex pgstattuple pgstattuple_approx phraseto_tsquery pi
    plainto_tsquery point popen position pow power quarter query_to_xml
    query_to_xml_and_xmlschema query_to_xmlschema querytree quote quote_ident quote_literal
    quote_nullable radians radius rand random random_bytes random_int random_normal
    range_adjacent range_merge regclass_to_text regexp_count regexp_instr regexp_like
    regexp_match regexp_matches regexp_replace regexp_split_to_array regexp_substr
    regnamespace_to_text regoper_to_text regoperator_to_text regproc_to_text
    regprocedure_to_text regrole_to_text regtype_to_text repeat replace reverse right round row
    row_count row_security_active row_to_json row_to_jsonb rpad rtrim scale schema schema_to_xml
    schema_to_xml_and_xmlschema schema_to_xmlschema sec_to_time second session_user set_bit
    set_byte set_config set_limit set_masklen setseed setval setweight sha sha1 sha2 sha224
    sha256 sha384 sha512 shobj_description show_limit show_trgm sign similar_escape
    similar_to_escape similarity similarity_dist similarity_op sin sind sinh skeys sleep slice
    slope soundex space spg_bt_index_check spg_build_time spg_edition spg_injection_attach
    spg_injection_detach spg_injection_notice_count spg_injection_wakeup spg_uptime_seconds
    spg_verify_heapam spg_version split_part sqrt starts_with str_to_date strcmp
    strict_word_similarity strict_word_similarity_commutator_op
    strict_word_similarity_dist_commutator_op strict_word_similarity_dist_op
    strict_word_similarity_op string_to_array strip strpos subdate substr substring
    substring_index subtime suppress_redundant_updates_trigger svals system_user table_to_xml
    table_to_xml_and_xmlschema table_to_xmlschema tan tand tanh tconvert text_ge text_gt
    text_larger text_le text_lt text_smaller text_starts_with textcat texteq textlen textne
    tidlarger tidsmaller time_format time_larger time_smaller time_to_sec timediff timeofday
    timestamp timestamp_larger timestamp_smaller timestampadd timestampdiff timestamptz_larger
    timestamptz_smaller timetz_larger timetz_smaller timezone to_ascii to_base64 to_bin to_char
    to_date to_days to_hex to_json to_jsonb to_number to_oct to_regclass to_regcollation
    to_regnamespace to_regoper to_regoperator to_regproc to_regprocedure to_regrole to_regtype
    to_regtypemod to_timestamp to_tsquery to_tsvector translate trim trim_array trim_scale trunc
    truncate ts_delete ts_filter ts_headline ts_lexize ts_rank ts_rank_cd ts_rewrite
    tsmultirange tsquery_and tsquery_not tsquery_or tsquery_phrase tsrange tstzmultirange
    tstzrange tsvector_length tsvector_to_array tsvector_update_trigger
    tsvector_update_trigger_column txid_current txid_current_if_assigned txid_current_snapshot
    txid_snapshot_xip txid_snapshot_xmax txid_snapshot_xmin txid_status txid_visible_in_snapshot
    ucase unhex unicode_assigned unicode_version unistr unix_timestamp upper upper_inc upper_inf
    user uuid uuid_extract_timestamp uuid_extract_version uuid_generate_v3 uuid_generate_v4
    uuid_generate_v5 uuid_generate_v7 uuid_nil uuid_ns_dns uuid_ns_oid uuid_ns_url uuid_ns_x500
    uuid_short uuidv7 vector_send verify_heapam version websearch_to_tsquery week weekday
    weekofyear width width_bucket word_similarity word_similarity_commutator_op
    word_similarity_dist_commutator_op word_similarity_dist_op word_similarity_op xid8_larger
    xid8_smaller xml xml_is_well_formed xml_is_well_formed_content xml_is_well_formed_document
    xmlcomment xmlconcat xmlconcat2 xmlelement xmlexists xmlforest xmltext xpath xpath_exists
    year yearweek
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_names_are_in_order_and_numbered_in_it() {
        let names = super::NAMES;
        assert!(names.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(
            names
                .iter()
                .enumerate()
                .all(|(i, (_, id))| usize::from(*id) == i)
        );
        assert!(names.len() < usize::from(super::NONE));
    }
}
