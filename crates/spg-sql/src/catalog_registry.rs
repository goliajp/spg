//! The one list of catalog relations SPG answers for, read by the parser
//! (which `pg_catalog.x` to rewrite), by `pg_class`, by `::regclass` and
//! by `information_schema`; a test asserts every table holding a
//! relation's columns names one here. Each oid is PostgreSQL 18.6's own,
//! and a contract: `'pg_type'::regclass` answering 1247 is observable.

/// `(name, oid, relkind, rewrite)` for every catalog relation SPG
/// answers for.
///
/// `rewrite` is the parser's question and not the catalog's: whether
/// `pg_catalog.x` is rewritten to the synthetic `__spg_pg_x` name. Four
/// relations answer through `meta_view_result` under their own bare
/// name instead, and rewriting them would mis-target the lookup — they
/// are `false` here and still get a `pg_class` row, which is the half
/// that was missing.
pub const CATALOG_RELATIONS: &[(&str, i64, &str, bool)] = &[
    ("pg_aggregate", 2600, "r", true),
    ("pg_am", 2601, "r", true),
    ("pg_amop", 2602, "r", true),
    ("pg_amproc", 2603, "r", true),
    ("pg_attrdef", 2604, "r", true),
    ("pg_attribute", 1249, "r", true),
    ("pg_auth_members", 1261, "r", true),
    ("pg_authid", 1260, "r", true),
    ("pg_cast", 2605, "r", true),
    ("pg_class", 1259, "r", true),
    ("pg_collation", 3456, "r", true),
    ("pg_constraint", 2606, "r", true),
    ("pg_conversion", 2607, "r", true),
    ("pg_database", 1262, "r", true),
    ("pg_db_role_setting", 2964, "r", true),
    ("pg_default_acl", 826, "r", true),
    ("pg_depend", 2608, "r", true),
    ("pg_description", 2609, "r", true),
    ("pg_enum", 3501, "r", true),
    ("pg_event_trigger", 3466, "r", true),
    ("pg_extension", 3079, "r", true),
    ("pg_file_settings", 12110, "v", true),
    ("pg_foreign_data_wrapper", 2328, "r", true),
    ("pg_foreign_server", 1417, "r", true),
    ("pg_foreign_table", 3118, "r", true),
    ("pg_group", 12010, "v", true),
    ("pg_hba_file_rules", 12114, "v", true),
    ("pg_ident_file_mappings", 12118, "v", true),
    ("pg_index", 2610, "r", true),
    ("pg_indexes", 12043, "v", true),
    ("pg_inherits", 2611, "r", true),
    ("pg_init_privs", 3394, "r", true),
    ("pg_language", 2612, "r", true),
    ("pg_largeobject", 2613, "r", true),
    ("pg_largeobject_metadata", 2995, "r", true),
    ("pg_matviews", 12038, "v", true),
    ("pg_namespace", 2615, "r", true),
    ("pg_opclass", 2616, "r", true),
    ("pg_operator", 2617, "r", true),
    ("pg_opfamily", 2753, "r", true),
    ("pg_parameter_acl", 6243, "r", true),
    ("pg_partitioned_table", 3350, "r", true),
    ("pg_policies", 12018, "v", true),
    ("pg_policy", 3256, "r", true),
    ("pg_prepared_statements", 12095, "v", true),
    ("pg_prepared_xacts", 12090, "v", true),
    ("pg_proc", 1255, "r", true),
    ("pg_publication", 6104, "r", true),
    ("pg_publication_namespace", 6237, "r", true),
    ("pg_publication_rel", 6106, "r", true),
    ("pg_publication_tables", 12068, "v", true),
    ("pg_range", 3541, "r", true),
    ("pg_replication_origin", 6000, "r", true),
    ("pg_replication_origin_status", 12343, "v", true),
    ("pg_replication_slots", 12261, "v", true),
    ("pg_rewrite", 2618, "r", true),
    ("pg_roles", 12000, "v", true),
    ("pg_rules", 12023, "v", true),
    ("pg_seclabel", 3596, "r", true),
    ("pg_seclabels", 12099, "v", true),
    ("pg_sequence", 2224, "r", true),
    ("pg_sequences", 12048, "v", true),
    ("pg_settings", 12104, "v", true),
    ("pg_shadow", 12005, "v", true),
    ("pg_shdepend", 1214, "r", true),
    ("pg_shdescription", 2396, "r", true),
    ("pg_shmem_allocations", 12134, "v", true),
    ("pg_shmem_allocations_numa", 12138, "v", true),
    ("pg_shseclabel", 3592, "r", true),
    ("pg_stat_archiver", 12289, "v", true),
    ("pg_stat_bgwriter", 12293, "v", true),
    ("pg_stat_checkpointer", 12297, "v", true),
    ("pg_stat_database", 12270, "v", true),
    ("pg_stat_io", 12301, "v", true),
    ("pg_stat_progress_analyze", 12309, "v", true),
    ("pg_stat_progress_create_index", 12324, "v", true),
    ("pg_stat_progress_vacuum", 12314, "v", true),
    ("pg_stat_replication", 12231, "v", true),
    ("pg_stat_slru", 12236, "v", true),
    ("pg_stat_subscription_stats", 12347, "v", true),
    ("pg_stat_user_functions", 12279, "v", true),
    ("pg_stat_user_indexes", 12196, "v", true),
    ("pg_stat_user_tables", 12165, "v", true),
    ("pg_stat_wal", 12305, "v", true),
    ("pg_statistic", 2619, "r", true),
    ("pg_statistic_ext", 3381, "r", true),
    ("pg_statistic_ext_data", 3429, "r", true),
    ("pg_stats", 12053, "v", true),
    ("pg_stats_ext", 12058, "v", true),
    ("pg_stats_ext_exprs", 12063, "v", true),
    ("pg_subscription", 6100, "r", true),
    ("pg_subscription_rel", 6102, "r", true),
    ("pg_tables", 12033, "v", true),
    ("pg_tablespace", 1213, "r", true),
    ("pg_timezone_abbrevs", 12122, "v", true),
    ("pg_timezone_names", 12126, "v", true),
    ("pg_transform", 3576, "r", true),
    ("pg_trigger", 2620, "r", true),
    ("pg_ts_config", 3602, "r", true),
    ("pg_ts_config_map", 3603, "r", true),
    ("pg_ts_dict", 3600, "r", true),
    ("pg_ts_parser", 3601, "r", true),
    ("pg_ts_template", 3764, "r", true),
    ("pg_type", 1247, "r", true),
    ("pg_user", 12014, "v", true),
    ("pg_user_mapping", 1418, "r", true),
    ("pg_user_mappings", 12338, "v", true),
    ("pg_views", 12028, "v", true),
    // 9.0.0 — the relations that answer through `meta_view_result`
    // under their own bare name. PostgreSQL has a `pg_class` row for
    // each (measured on 18.6); SPG answered the query and had none, so
    // `information_schema` could not list them.
    ("pg_locks", 12073, "v", false),
    ("pg_stat_activity", 12226, "v", false),
    ("pg_statio_user_tables", 12183, "v", false),
    ("pg_aios", 12355, "v", false),
    ("pg_available_extension_versions", 12085, "v", false),
    ("pg_available_extensions", 12081, "v", false),
    ("pg_backend_memory_contexts", 12142, "v", false),
    ("pg_config", 12130, "v", false),
    ("pg_cursors", 12077, "v", false),
    ("pg_stat_all_indexes", 12187, "v", false),
    ("pg_stat_all_tables", 12146, "v", false),
    ("pg_stat_database_conflicts", 12275, "v", false),
    ("pg_stat_gssapi", 12257, "v", false),
    ("pg_stat_progress_basebackup", 12329, "v", false),
    ("pg_stat_progress_cluster", 12319, "v", false),
    ("pg_stat_progress_copy", 12333, "v", false),
    ("pg_stat_recovery_prefetch", 12244, "v", false),
    ("pg_stat_replication_slots", 12266, "v", false),
    ("pg_stat_ssl", 12253, "v", false),
    ("pg_stat_subscription", 12248, "v", false),
    ("pg_stat_sys_indexes", 12192, "v", false),
    ("pg_stat_sys_tables", 12156, "v", false),
    ("pg_stat_wal_receiver", 12240, "v", false),
    ("pg_stat_xact_all_tables", 12151, "v", false),
    ("pg_stat_xact_sys_tables", 12161, "v", false),
    ("pg_stat_xact_user_functions", 12284, "v", false),
    ("pg_stat_xact_user_tables", 12170, "v", false),
    ("pg_statio_all_indexes", 12200, "v", false),
    ("pg_statio_all_sequences", 12213, "v", false),
    ("pg_statio_all_tables", 12174, "v", false),
    ("pg_statio_sys_indexes", 12205, "v", false),
    ("pg_statio_sys_sequences", 12218, "v", false),
    ("pg_statio_sys_tables", 12179, "v", false),
    ("pg_statio_user_indexes", 12209, "v", false),
    ("pg_statio_user_sequences", 12222, "v", false),
    ("pg_wait_events", 12351, "v", false),
];

/// The oid PostgreSQL 18.6 gives this catalog relation, if SPG
/// answers for it.
#[must_use]
pub fn catalog_relation_oid(name: &str) -> Option<i64> {
    CATALOG_RELATIONS
        .iter()
        .find(|(n, _, _, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, oid, _, _)| *oid)
}

/// Whether a system catalog relation is numbered `oid`.
#[must_use]
pub fn is_catalog_relation_oid(oid: i64) -> bool {
    CATALOG_RELATIONS.iter().any(|(_, o, _, _)| *o == oid)
}

/// Whether `pg_catalog.<name>` is rewritten to SPG's synthetic name —
/// the parser's gate. A relation that answers under its own bare name
/// is `false`: rewriting it would mis-target the lookup.
#[must_use]
pub fn is_rewritten_catalog(name: &str) -> bool {
    CATALOG_RELATIONS
        .iter()
        .any(|(n, _, _, rewrite)| *rewrite && n.eq_ignore_ascii_case(name))
}

/// Whether SPG answers for this catalog relation at all, however it is
/// reached. `pg_class` lists every one of them.
#[must_use]
pub fn is_catalog_relation(name: &str) -> bool {
    CATALOG_RELATIONS
        .iter()
        .any(|(n, _, _, _)| n.eq_ignore_ascii_case(name))
}

/// `information_schema`'s own oid on PostgreSQL 18.6.
pub const INFORMATION_SCHEMA_OID: i64 = 13293;

/// `(name, oid, relkind)` for every relation of `information_schema`, read
/// off PostgreSQL 18.6's own `pg_class` like the list above.
pub const INFORMATION_SCHEMA_RELATIONS: &[(&str, i64, &str)] = &[
    ("_pg_foreign_data_wrappers", 13592, "v"),
    ("_pg_foreign_servers", 13604, "v"),
    ("_pg_foreign_table_columns", 13583, "v"),
    ("_pg_foreign_tables", 13616, "v"),
    ("_pg_user_mappings", 13629, "v"),
    ("administrable_role_authorizations", 13327, "v"),
    ("applicable_roles", 13322, "v"),
    ("attributes", 13331, "v"),
    ("character_sets", 13336, "v"),
    ("check_constraint_routine_usage", 13341, "v"),
    ("check_constraints", 13346, "v"),
    ("collation_character_set_applicability", 13356, "v"),
    ("collations", 13351, "v"),
    ("column_column_usage", 13361, "v"),
    ("column_domain_usage", 13366, "v"),
    ("column_options", 13588, "v"),
    ("column_privileges", 13371, "v"),
    ("column_udt_usage", 13376, "v"),
    ("columns", 13381, "v"),
    ("constraint_column_usage", 13386, "v"),
    ("constraint_table_usage", 13391, "v"),
    ("data_type_privileges", 13573, "v"),
    ("domain_constraints", 13396, "v"),
    ("domain_udt_usage", 13401, "v"),
    ("domains", 13405, "v"),
    ("element_types", 13578, "v"),
    ("enabled_roles", 13410, "v"),
    ("foreign_data_wrapper_options", 13596, "v"),
    ("foreign_data_wrappers", 13600, "v"),
    ("foreign_server_options", 13608, "v"),
    ("foreign_servers", 13612, "v"),
    ("foreign_table_options", 13621, "v"),
    ("foreign_tables", 13625, "v"),
    ("information_schema_catalog_name", 13313, "v"),
    ("key_column_usage", 13414, "v"),
    ("parameters", 13419, "v"),
    ("referential_constraints", 13424, "v"),
    ("role_column_grants", 13429, "v"),
    ("role_routine_grants", 13443, "v"),
    ("role_table_grants", 13506, "v"),
    ("role_udt_grants", 13535, "v"),
    ("role_usage_grants", 13544, "v"),
    ("routine_column_usage", 13433, "v"),
    ("routine_privileges", 13438, "v"),
    ("routine_routine_usage", 13447, "v"),
    ("routine_sequence_usage", 13452, "v"),
    ("routine_table_usage", 13457, "v"),
    ("routines", 13462, "v"),
    ("schemata", 13467, "v"),
    ("sequences", 13471, "v"),
    ("sql_features", 13476, "r"),
    ("sql_implementation_info", 13481, "r"),
    ("sql_parts", 13486, "r"),
    ("sql_sizing", 13491, "r"),
    ("table_constraints", 13496, "v"),
    ("table_privileges", 13501, "v"),
    ("tables", 13510, "v"),
    ("transforms", 13515, "v"),
    ("triggered_update_columns", 13520, "v"),
    ("triggers", 13525, "v"),
    ("udt_privileges", 13530, "v"),
    ("usage_privileges", 13539, "v"),
    ("user_defined_types", 13548, "v"),
    ("user_mapping_options", 13634, "v"),
    ("user_mappings", 13639, "v"),
    ("view_column_usage", 13553, "v"),
    ("view_routine_usage", 13558, "v"),
    ("view_table_usage", 13563, "v"),
    ("views", 13568, "v"),
];

/// The oid of `information_schema.<name>`.
#[must_use]
pub fn information_schema_relation_oid(name: &str) -> Option<i64> {
    INFORMATION_SCHEMA_RELATIONS
        .iter()
        .find(|(n, ..)| n.eq_ignore_ascii_case(name))
        .map(|(_, oid, _)| *oid)
}

/// The `information_schema` relation an oid names.
#[must_use]
pub fn information_schema_relation_for_oid(oid: i64) -> Option<&'static str> {
    INFORMATION_SCHEMA_RELATIONS
        .iter()
        .find(|(_, o, _)| *o == oid)
        .map(|(n, ..)| *n)
}
