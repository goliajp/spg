//! 9.2.0 — a session's temporary table shadows a built-in type of its
//! name wherever the temporary schema comes before `pg_catalog`: first
//! when the search path does not list `pg_temp`, else where the path
//! lists it ahead of `pg_catalog`. With `CREATE TEMP TABLE text (a int)`
//! under the default path SPG read `'1'::text` as the built-in. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn all(e: &mut Engine, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(run(e, sql), *want, "{sql}");
    }
}

// PostgreSQL adds `DETAIL:  Missing left parenthesis.`, which SPG does not send
const MALFORMED_X: &str = "ERROR:  22P02: malformed record literal: \"x\"";

#[test]
fn a_temporary_table_shadows_a_built_in_type_of_its_name() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("SELECT pg_typeof('x'::text)::oid::int8 = 25", "t"),
            ("CREATE TEMP TABLE text (a int)", ""),
            ("SELECT 'x'::text", MALFORMED_X),
            ("SELECT CAST('x' AS text)", MALFORMED_X),
            ("SELECT ('(5)'::text).a", "5"),
            ("SELECT pg_typeof('(1)'::text)::oid::int8 = 25", "f"),
            ("SELECT 'x'::pg_catalog.text", "x"),
            ("SET search_path = public, pg_temp", ""),
            ("SELECT pg_typeof('(1)'::text)::oid::int8 = 25", "t"),
            ("SET search_path = pg_temp, pg_catalog, public", ""),
            ("SELECT 'x'::text", MALFORMED_X),
            ("SET search_path = pg_catalog, pg_temp, public", ""),
            ("SELECT 'x'::text", "x"),
        ],
    );
}

#[test]
fn a_built_in_a_temporary_table_shadows_shows_with_pg_catalog() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TEMP TABLE text (a int)", ""),
            ("SELECT 'text'::regtype::oid::int8 = 25", "f"),
            (
                "SELECT 'pg_catalog.text'::regtype, 'pg_catalog.text'::regtype::oid::int8 = 25",
                "pg_catalog.text|t",
            ),
            (
                "SELECT x::regtype FROM (VALUES ('pg_catalog.text')) v(x)",
                "pg_catalog.text",
            ),
            (
                "SELECT 25::regtype, format_type(25, NULL)",
                "pg_catalog.text|pg_catalog.text",
            ),
            ("SELECT pg_typeof('x'::pg_catalog.text)", "pg_catalog.text"),
            ("SELECT pg_typeof('(1)'::text)", "text"),
            ("CREATE TEMP TABLE ta (c text)", ""),
            (
                "SELECT atttypid::int8 = 25, format_type(atttypid, atttypmod) FROM pg_attribute \
                 WHERE attrelid = 'ta'::regclass AND attname = 'c'",
                "f|text",
            ),
        ],
    );
}

#[test]
fn a_built_in_shows_bare_where_the_path_lists_pg_temp_after_pg_catalog() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TEMP TABLE text (a int)", ""),
            ("SET search_path = pg_catalog, pg_temp, public", ""),
            ("SELECT 25::regtype, pg_typeof('x'::text)", "text|text"),
            ("SET search_path = public, pg_temp", ""),
            ("SELECT 25::regtype", "text"),
            ("SET search_path = pg_temp, pg_catalog", ""),
            ("SELECT 25::regtype", "pg_catalog.text"),
        ],
    );
}

const NO_OPERATOR: &str = "\nHINT:  No operator matches the given name and argument types. You \
                           might need to add explicit type casts.";

#[test]
fn an_operator_error_names_a_shadowed_built_in_with_pg_catalog() {
    let mut e = Engine::new();
    let refused = |sig: &str| format!("ERROR:  42883: operator does not exist: {sig}{NO_OPERATOR}");
    run(&mut e, "CREATE TEMP TABLE text (a int)");
    for (sql, sig) in [
        (
            "SELECT 'a'::pg_catalog.text - 1",
            "pg_catalog.text - integer",
        ),
        (
            "SELECT 1 + 'a'::pg_catalog.text",
            "integer + pg_catalog.text",
        ),
        (
            "SELECT 'a'::pg_catalog.text - 1::int8",
            "pg_catalog.text - bigint",
        ),
    ] {
        assert_eq!(run(&mut e, sql), refused(sig), "{sql}");
    }
    run(&mut e, "SET search_path = pg_catalog, pg_temp, public");
    assert_eq!(
        run(&mut e, "SELECT 'a'::text - 1"),
        refused("text - integer")
    );
}
