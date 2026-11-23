//! 9.2.0 — the visibility functions psql filters its listings with
//! (`\dT`, `\dS`, `\do`, `\dF` …) answered NULL for most built-ins: every
//! operator class and family, text search object and most types,
//! relations and operators, so psql listed none of them. An object in
//! pg_catalog is visible, one in information_schema is not, and an oid that
//! names nothing is NULL, as in PostgreSQL 18.6.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn built_ins_are_visible_where_postgresql_finds_them() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "SELECT pg_type_is_visible(13307), pg_type_is_visible('int4'::regtype), \
             pg_table_is_visible('pg_class'::regclass), \
             pg_operator_is_visible('+(int4,int4)'::regoperator), pg_opclass_is_visible(1978), \
             pg_opfamily_is_visible(1976), pg_ts_config_is_visible('english'::regconfig), \
             pg_ts_dict_is_visible('simple'::regdictionary), pg_ts_parser_is_visible(3722), \
             pg_ts_template_is_visible(3727), pg_function_is_visible(13298)",
            "f|t|t|t|t|t|t|t|t|t|f",
        ),
        (
            "SELECT pg_opfamily_is_visible(999999), pg_statistics_obj_is_visible(999999), \
             pg_ts_parser_is_visible(999999)",
            "||",
        ),
        (
            "SELECT (SELECT count(*) FROM pg_type WHERE pg_type_is_visible(oid) IS NULL) \
             + (SELECT count(*) FROM pg_class WHERE pg_table_is_visible(oid) IS NULL) \
             + (SELECT count(*) FROM pg_operator WHERE pg_operator_is_visible(oid) IS NULL) \
             + (SELECT count(*) FROM pg_opclass WHERE pg_opclass_is_visible(oid) IS NULL) \
             + (SELECT count(*) FROM pg_opfamily WHERE pg_opfamily_is_visible(oid) IS NULL) \
             + (SELECT count(*) FROM pg_ts_dict WHERE pg_ts_dict_is_visible(oid) IS NULL) \
             + (SELECT count(*) FROM pg_proc WHERE pg_function_is_visible(oid) IS NULL)",
            "0",
        ),
        // psql's \dF
        (
            "SELECT count(*) FROM pg_ts_config c WHERE pg_ts_config_is_visible(c.oid)",
            "5",
        ),
        // information_schema's helpers are reached through their schema only
        (
            "SELECT 13298::regproc, 13298::regprocedure, \
             'information_schema._pg_char_max_length'::regproc::oid, \
             to_regproc('_pg_char_max_length'), to_regproc('1242'), to_regproc('-')",
            "information_schema._pg_char_max_length|\
             information_schema._pg_char_max_length(oid,integer)|13298||boolin|-",
        ),
        // and its domains likewise
        (
            "SELECT 'information_schema.cardinal_number'::regtype::oid, \
             to_regtype('INFORMATION_SCHEMA.YES_OR_NO'), to_regtype('cardinal_number')",
            "13307|information_schema.yes_or_no|",
        ),
        (
            "SELECT pronamespace, pg_get_function_arguments(oid) FROM pg_proc WHERE oid = 13298",
            "13293|typid oid, typmod integer",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    e.execute("CREATE TABLE sv (a int, b int)").unwrap();
    e.execute("CREATE STATISTICS sv_s ON a, b FROM sv").unwrap();
    assert_eq!(
        run(
            &mut e,
            "SELECT pg_statistics_obj_is_visible(oid) FROM pg_statistic_ext WHERE stxname = 'sv_s'"
        ),
        "t"
    );
}
