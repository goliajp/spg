//! v7.37.17 (17.6 siblings) — SRF settings/metadata reader probes:
//! pg_get_keywords / pg_options_to_table / pg_timezone_names /
//! pg_partition_tree / etc.

use spg_engine::Engine;

/// Each answers rather than refusing; what they answer is checked where
/// SPG implements them (`pg_options_to_table` and `pg_partition_tree` are
/// sets in a target list, as PostgreSQL 18.6 answers them).
#[test]
fn srf_metadata_probes_answer() {
    let mut e = Engine::new();
    for f in &[
        "pg_get_keywords()",
        "pg_options_to_table('{}'::text[])",
        "pg_show_all_settings()",
        "pg_show_all_file_settings()",
        "pg_timezone_names()",
        "pg_timezone_abbrevs()",
        "pg_mcv_list_items('x'::bytea)",
        "pg_ls_logicalmapdir()",
        "pg_ls_logicalsnapdir()",
    ] {
        let sql = format!("SELECT {f}");
        e.execute(&sql)
            .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    }
}
