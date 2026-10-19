//! 9.2.0 — `pg_proc` lists the set-returning built-ins SPG runs
//! (`generate_series`, `unnest`, `json_each`, `pg_get_keywords`, …) with
//! PostgreSQL 18.6's `proretset`, `prorows`, volatility, strictness and
//! signature. `proretset` was true for window functions and false for
//! every set-returning one, and most of them had no row at all.
//!
//! Each statement's expected text is PostgreSQL 18.6's output for it, as
//! psql prints it unaligned.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn run(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(|v| match v {
                        Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
                        other => spg_engine::eval::value_to_text(other),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Ok(_) => String::new(),
        Err(err) => format!("ERROR: {err}"),
    }
}

#[test]
fn set_returning_builtins_are_catalogued_as_postgres_does() {
    let mut e = Engine::new();
    for (sql, want) in CASES {
        assert_eq!(&run(&mut e, sql), want, "{sql}");
    }
}

const CASES: &[(&str, &str)] = &[
    (
        "SELECT proname, proretset, prorows, prokind FROM pg_proc WHERE proname IN ('row_number','count','lag') AND pronamespace = 11 ORDER BY 1, 2, 3",
        "count|f|0|a\ncount|f|0|a\nlag|f|0|w\nlag|f|0|w\nlag|f|0|w\nrow_number|f|0|w",
    ),
    (
        "SELECT oid, proname, proretset, prorows, provolatile, proisstrict, pronargs, prorettype, proargtypes::text FROM pg_proc WHERE oid IN (938,939,1066,1067,1068,1069,1191,1192,1293,1371,1686,1689,1936,2022,2084,2282,2289,2306,2331,2556,2625,2763,2764,2765,2766,2856,2947,3035,3082,3083,3084,3099,3205,3208,3219,3259,3260,3297,3318,3322,3329,3353,3354,3400,3401,3423,3425,3465,3475,3491,3566,3713,3714,3715,3716,3782,3783,3784,3785,3819,3931,3932,3955,3957,3958,3959,3961,3969,4006,4568,5029,5030,5031,5052,5064,6014,6118,6119,6160,6161,6183,6184,6214,6248,6250,6270,6271,6272) ORDER BY oid",
        "938|generate_series|t|1000|i|t|3|1114|1114 1114 1186\n939|generate_series|t|1000|s|t|3|1184|1184 1184 1186\n1066|generate_series|t|1000|i|t|3|23|23 23 23\n1067|generate_series|t|1000|i|t|2|23|23 23\n1068|generate_series|t|1000|i|t|3|20|20 20 20\n1069|generate_series|t|1000|i|t|2|20|20 20\n1191|generate_subscripts|t|1000|i|t|3|23|2277 23 16\n1192|generate_subscripts|t|1000|i|t|2|23|2277 23\n1293|unnest|t|100|i|t|1|3831|4537\n1371|pg_lock_status|t|1000|v|t|0|2249|\n1686|pg_get_keywords|t|500|s|t|0|2249|\n1689|aclexplode|t|10|s|t|1|2249|1034\n1936|pg_stat_get_backend_idset|t|100|s|t|0|23|\n2022|pg_stat_get_activity|t|100|s|f|1|2249|23\n2084|pg_show_all_settings|t|1000|s|t|0|2249|\n2282|pg_get_backend_memory_contexts|t|100|v|t|0|2249|\n2289|pg_options_to_table|t|3|s|t|1|2249|1009\n2306|pg_stat_get_slru|t|100|s|f|0|2249|\n2331|unnest|t|100|i|t|1|2283|2277\n2556|pg_tablespace_databases|t|1000|s|t|1|26|26\n2625|pg_ls_dir|t|1000|v|t|1|25|25\n2763|regexp_matches|t|1|i|t|2|1009|25 25\n2764|regexp_matches|t|10|i|t|3|1009|25 25 25\n2765|regexp_split_to_table|t|1000|i|t|2|25|25 25\n2766|regexp_split_to_table|t|1000|i|t|3|25|25 25 25\n2856|pg_timezone_names|t|1000|s|t|0|2249|\n2947|txid_snapshot_xip|t|50|i|t|1|20|2970\n3035|pg_listening_channels|t|10|s|t|0|25|\n3082|pg_available_extensions|t|100|s|t|0|2249|\n3083|pg_available_extension_versions|t|100|s|t|0|2249|\n3084|pg_extension_update_paths|t|100|s|t|1|2249|19\n3099|pg_stat_get_wal_senders|t|10|s|f|0|2249|\n3205|json_to_recordset|t|100|s|f|1|2249|114\n3208|jsonb_each|t|100|i|t|1|2249|3802\n3219|jsonb_array_elements|t|100|i|t|1|3802|3802\n3259|generate_series|t|1000|i|t|3|1700|1700 1700 1700\n3260|generate_series|t|1000|i|t|2|1700|1700 1700\n3297|pg_ls_dir|t|1000|v|t|3|25|25 16 16\n3318|pg_stat_get_progress_info|t|100|s|t|1|2249|25\n3322|unnest|t|10|i|t|1|2249|3614\n3329|pg_show_all_file_settings|t|1000|v|t|0|2249|\n3353|pg_ls_logdir|t|20|v|t|0|2249|\n3354|pg_ls_waldir|t|20|v|t|0|2249|\n3400|pg_config|t|23|s|t|0|2249|\n3401|pg_hba_file_rules|t|1000|v|t|0|2249|\n3423|pg_partition_tree|t|1000|v|t|1|2249|2205\n3425|pg_partition_ancestors|t|10|v|t|1|2205|2205\n3465|jsonb_array_elements_text|t|100|i|t|1|25|3802\n3475|jsonb_populate_recordset|t|100|s|f|2|2283|2283 3802\n3491|jsonb_to_recordset|t|100|s|f|1|2249|3802\n3566|pg_event_trigger_dropped_objects|t|100|s|t|0|2249|\n3713|ts_token_type|t|16|i|t|1|2249|26\n3714|ts_token_type|t|16|s|t|1|2249|25\n3715|ts_parse|t|1000|i|t|2|2249|26 25\n3716|ts_parse|t|1000|s|t|2|2249|25 25\n3782|pg_logical_slot_get_changes|t|1000|v|f|4|2249|19 3220 23 1009\n3783|pg_logical_slot_get_binary_changes|t|1000|v|f|4|2249|19 3220 23 1009\n3784|pg_logical_slot_peek_changes|t|1000|v|f|4|2249|19 3220 23 1009\n3785|pg_logical_slot_peek_binary_changes|t|1000|v|f|4|2249|19 3220 23 1009\n3819|pg_get_multixact_members|t|1000|v|t|1|2249|28\n3931|jsonb_object_keys|t|100|i|t|1|25|3802\n3932|jsonb_each_text|t|100|i|t|1|2249|3802\n3955|json_array_elements|t|100|i|t|1|114|114\n3957|json_object_keys|t|100|i|t|1|25|114\n3958|json_each|t|100|i|t|1|2249|114\n3959|json_each_text|t|100|i|t|1|2249|114\n3961|json_populate_recordset|t|100|s|f|3|2283|2283 114 16\n3969|json_array_elements_text|t|100|i|t|1|25|114\n4006|jsonb_path_query|t|1000|i|t|4|3802|3802 4072 3802 16\n4568|pg_event_trigger_ddl_commands|t|100|s|t|0|2249|\n5029|pg_ls_tmpdir|t|20|v|t|0|2249|\n5030|pg_ls_tmpdir|t|20|v|t|1|2249|26\n5031|pg_ls_archive_statusdir|t|20|v|t|0|2249|\n5052|pg_get_shmem_allocations|t|50|v|t|0|2249|\n5064|pg_snapshot_xip|t|50|i|t|1|5069|5038\n6014|pg_show_replication_origin_status|t|100|v|f|0|2249|\n6118|pg_stat_get_subscription|t|10|s|f|1|2249|26\n6119|pg_get_publication_tables|t|1000|s|t|1|2249|1009\n6160|string_to_table|t|1000|i|f|2|25|25 25\n6161|string_to_table|t|1000|i|f|3|25|25 25 25\n6183|ts_debug|t|1000|s|t|2|2249|3734 25\n6184|ts_debug|t|1000|s|t|1|2249|25\n6214|pg_stat_get_io|t|30|v|t|0|2249|\n6248|pg_stat_get_recovery_prefetch|t|1|v|t|0|2249|\n6250|pg_ident_file_mappings|t|1000|v|t|0|2249|\n6270|pg_ls_logicalsnapdir|t|20|v|t|0|2249|\n6271|pg_ls_logicalmapdir|t|20|v|t|0|2249|\n6272|pg_ls_replslotdir|t|20|v|t|1|2249|25",
    ),
    ("SELECT count(*) = count(DISTINCT oid) FROM pg_proc", "t"),
];
