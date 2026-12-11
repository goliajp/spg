//! 9.2.0 — a built-in type name in a `LANGUAGE sql` function body is read
//! under the search path of the call, as PostgreSQL 18.6 parses the body
//! when it runs it, while a column DEFAULT or CHECK keeps the type its
//! CREATE read. With a table `s.int4range` under `search_path = s,
//! pg_catalog`, or a temporary table `int4range` under the default path, a
//! body's `'(1)'::int4range` was read as the built-in range and refused as
//! a malformed range literal. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

/// Each statement's outcome; a wanted value ending in `…` is the start of
/// an error PostgreSQL follows with a DETAIL SPG words otherwise.
fn all(e: &mut Engine, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        let got = run(e, sql);
        match want.strip_suffix('…') {
            Some(head) => assert!(got.starts_with(head), "{sql}: {got}"),
            None => assert_eq!(got, *want, "{sql}"),
        }
    }
}

const MALFORMED_RANGE: &str = "ERROR:  22P02: malformed range literal: \"(1)\"…";

#[test]
fn a_function_body_reads_a_shadowed_built_in_under_the_path_of_the_call() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s", ""),
            ("CREATE TABLE s.int4range (a int)", ""),
            ("SET search_path = s, pg_catalog", ""),
            (
                "CREATE FUNCTION f() RETURNS text LANGUAGE sql AS \
                 $$SELECT pg_typeof('(1)'::int4range)::text$$",
                "",
            ),
            ("SELECT f()", "int4range"),
            (
                "CREATE FUNCTION g() RETURNS text LANGUAGE sql AS \
                 $$SELECT ('(1)'::int4range)::text$$",
                "",
            ),
            ("SELECT g()", "(1)"),
            (
                "CREATE FUNCTION q() RETURNS SETOF text LANGUAGE sql AS \
                 $$SELECT pg_typeof('(1)'::int4range)::text FROM (VALUES (1), (2)) v(a)$$",
                "",
            ),
            ("SELECT * FROM q()", "int4range\nint4range"),
            ("SET search_path = pg_catalog, s", ""),
            ("SELECT s.f()", MALFORMED_RANGE),
            ("SELECT s.g()", MALFORMED_RANGE),
        ],
    );
}

#[test]
fn a_default_and_a_check_keep_the_type_their_create_read() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s", ""),
            ("CREATE TABLE s.int4range (a int)", ""),
            ("SET search_path = s, pg_catalog", ""),
            (
                "CREATE TABLE s.d1 (x text DEFAULT pg_typeof('(1)'::int4range)::text, \
                 y text CHECK (pg_typeof('(1)'::int4range)::text <> 'zz'))",
                "",
            ),
            ("SET search_path = pg_catalog, s", ""),
            ("INSERT INTO s.d1 DEFAULT VALUES", ""),
            ("SELECT x FROM s.d1", "s.int4range"),
            (
                "CREATE TABLE s.d2 (x text DEFAULT pg_typeof('[1,2)'::int4range)::text, \
                 y text CHECK (('[1,2)'::int4range)::text <> 'zz'))",
                "",
            ),
            ("SET search_path = s, pg_catalog", ""),
            ("INSERT INTO s.d2 (y) VALUES ('q')", ""),
            ("SELECT * FROM s.d2", "pg_catalog.int4range|q"),
        ],
    );
}

#[test]
fn a_function_body_reads_a_temporary_table_of_a_built_in_name() {
    let mut e = Engine::new();
    let is_range = "(pg_typeof('(1,2)'::int4range)::oid = 3904)::text";
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s2", ""),
            (
                &format!(
                    "CREATE FUNCTION s2.f() RETURNS text LANGUAGE sql AS $$SELECT {is_range}$$"
                ),
                "",
            ),
            (
                &format!(
                    "CREATE FUNCTION s2.q() RETURNS SETOF text LANGUAGE sql AS \
                     $$SELECT {is_range} FROM (VALUES (1), (2)) v(a)$$"
                ),
                "",
            ),
            (
                "CREATE TABLE s2.d3 (x text DEFAULT pg_typeof('[1,2)'::int4range)::text, \
                 y text CHECK (pg_typeof('[1,2)'::int4range)::text <> 'zz'))",
                "",
            ),
            ("SELECT s2.f()", "true"),
            ("CREATE TEMP TABLE int4range (a int, b int)", ""),
            (
                "SELECT s2.f(), pg_typeof('(1,2)'::int4range)",
                "false|int4range",
            ),
            ("SELECT * FROM s2.q()", "false\nfalse"),
            ("INSERT INTO s2.d3 (y) VALUES ('q')", ""),
            ("SELECT * FROM s2.d3", "pg_catalog.int4range|q"),
            (
                "CREATE TEMP TABLE d4 (x text DEFAULT pg_typeof('(1,2)'::int4range)::text, \
                 y text CHECK (pg_typeof('(1,2)'::int4range)::text <> 'zz'))",
                "",
            ),
            ("SET search_path = pg_catalog, pg_temp", ""),
            ("INSERT INTO d4 (y) VALUES ('q')", ""),
            ("SELECT * FROM d4", "pg_temp.int4range|q"),
            ("SELECT s2.f()", "true"),
            ("SET search_path = pg_temp, pg_catalog", ""),
            ("SELECT s2.f()", "false"),
        ],
    );
}

#[test]
fn a_type_written_with_pg_temp_is_the_temporary_tables_row_type() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TEMP TABLE int4range (a int)", ""),
            ("SELECT pg_typeof('(1)'::int4range)", "int4range"),
            ("SET search_path = pg_catalog, pg_temp", ""),
            (
                "SELECT pg_typeof('(1)'::pg_temp.int4range), pg_typeof('[1,2)'::int4range)",
                "pg_temp.int4range|int4range",
            ),
            ("CREATE TEMP TABLE text (a int)", ""),
            ("SELECT pg_typeof('(1)'::pg_temp.text)", "pg_temp.text"),
            ("SELECT pg_typeof('x'::text)", "text"),
            ("SET search_path = pg_temp, pg_catalog", ""),
            (
                "SELECT pg_typeof('(1)'::pg_temp.int4range), \
                 pg_typeof('[1,2)'::pg_catalog.int4range)",
                "int4range|pg_catalog.int4range",
            ),
        ],
    );
}

#[test]
fn a_maintenance_operation_reads_a_body_with_pg_temp_after_pg_catalog() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s3", ""),
            (
                "CREATE FUNCTION s3.f() RETURNS text LANGUAGE sql AS \
                 $$SELECT (pg_typeof('(1,2)'::int4range)::oid = 3904)::text$$",
                "",
            ),
            ("CREATE TEMP TABLE int4range (a int, b int)", ""),
            ("SELECT s3.f()", "false"),
            ("CREATE MATERIALIZED VIEW s3.mv AS SELECT s3.f() AS v", ""),
            ("SELECT * FROM s3.mv", "true"),
            ("REFRESH MATERIALIZED VIEW s3.mv", ""),
            ("SELECT * FROM s3.mv", "true"),
            (
                "CREATE FUNCTION s3.h() RETURNS text LANGUAGE sql AS \
                 $$SELECT pg_typeof('(1,2)'::pg_catalog.int4range)::text FROM (VALUES (1)) v(a)$$",
                "",
            ),
            ("SELECT s3.h()", "pg_catalog.int4range"),
            ("CREATE MATERIALIZED VIEW s3.mh AS SELECT s3.h() AS v", ""),
            ("SELECT * FROM s3.mh", "int4range"),
        ],
    );
}
