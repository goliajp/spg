//! 9.2.0 — every built-in overload a call reaches is in `pg_proc`, as
//! PostgreSQL 18.6 lists it: 412 more (`area(box)`, `format_type(oid,
//! integer)`, `textlen(text)` …), so `::regprocedure`, a privilege check
//! and `\df` find what a call finds. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_function_a_call_reaches_is_in_pg_proc() {
    let mut e = Engine::new();
    run(
        &mut e,
        "CREATE TABLE qd (a text DEFAULT quote_literal('x'), b text DEFAULT quote_ident('y'))",
    );
    for (sql, want) in [
        // a default's constant is typed off every overload pg_proc lists
        (
            "SELECT string_agg(pg_get_expr(adbin, adrelid), ' ' ORDER BY adnum) FROM pg_attrdef \
             WHERE adrelid = 'qd'::regclass",
            "quote_literal('x'::text) quote_ident('y'::text)",
        ),
        (
            "SELECT 'area(box)'::regprocedure::oid, 'textlen(text)'::regprocedure::oid, \
             'format_type(oid, integer)'::regprocedure",
            "975|1257|format_type(oid,integer)",
        ),
        (
            "SELECT oid, proname, pronargs, prorettype::regtype, proargtypes::text FROM pg_proc \
             WHERE oid IN (975, 1081, 1257) ORDER BY oid",
            "975|area|1|double precision|603\n1081|format_type|2|text|26 23\n1257|textlen|1|integer|25",
        ),
        (
            "SELECT has_function_privilege('textlen(text)', 'execute')",
            "t",
        ),
        // its volatility, parallel safety, strictness and description are PostgreSQL's
        (
            "SELECT provolatile, proparallel, proisstrict, obj_description(1081, 'pg_proc') \
             FROM pg_proc WHERE oid = 1081",
            "s|s|f|format a type oid and atttypmod to canonical SQL",
        ),
        // and so are every other built-in's: now() is stable, random() volatile and restricted
        (
            "SELECT provolatile, proparallel FROM pg_proc WHERE oid = 'now()'::regprocedure",
            "s|s",
        ),
        (
            "SELECT provolatile, proparallel FROM pg_proc WHERE oid = 'random()'::regprocedure",
            "v|r",
        ),
        // an operator names its function, which a call reaches
        (
            "SELECT oprcode::oid, oprcode FROM pg_operator WHERE oid IN (96, 596) ORDER BY oid",
            "65|int4eq\n230|dsqrt",
        ),
        ("SELECT int4eq(1, 1), dsqrt(4::float8)", "t|2"),
        // a function answers the type pg_proc says it returns
        (
            "SELECT pg_typeof(pg_client_encoding()), pg_typeof(getdatabaseencoding()), \
             pg_typeof(pg_stat_get_db_numbackends(1)), pg_typeof(pg_stat_get_db_blk_read_time(1)), \
             pg_typeof(pg_stat_get_function_total_time(1)), pg_typeof(pg_stat_get_snapshot_timestamp()), \
             pg_typeof(pg_stat_get_checkpointer_stat_reset_time()), pg_typeof(pg_stat_get_checkpointer_write_time())",
            "name|name|integer|double precision|double precision|timestamp with time zone|\
             timestamp with time zone|double precision",
        ),
        (
            "SELECT p.prorettype::regtype FROM pg_proc p WHERE p.oid IN (1741, 1706, 810) ORDER BY p.oid",
            "name\nnumeric\nnumeric",
        ),
        // lo_import and lo_export are a superuser's, as PostgreSQL revokes them from PUBLIC
        (
            "SELECT p.proname, pg_get_function_identity_arguments(p.oid) FROM pg_init_privs i \
             JOIN pg_proc p ON p.oid = i.objoid WHERE p.proname IN ('lo_import', 'lo_export') \
             ORDER BY 1, 2",
            "lo_export|oid, text\nlo_import|text\nlo_import|text, oid",
        ),
        // a name several overloads share, by the operand types, shown qualified or not
        (
            "SELECT oid, oprcode::oid FROM pg_operator WHERE oid IN (3285, 5005) ORDER BY oid",
            "3285|3302\n5005|5003",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    run(&mut e, "CREATE ROLE lr");
    run(&mut e, "SET ROLE lr");
    assert_eq!(
        run(
            &mut e,
            "SELECT has_function_privilege('lo_import(text)', 'execute')"
        ),
        "f"
    );
}
