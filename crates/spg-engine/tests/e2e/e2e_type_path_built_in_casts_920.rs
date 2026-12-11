//! 9.2.0 — a built-in type that has no SQL name of its own (`int4range`,
//! `float8`, `point`, `inet`) is the built-in where the search path
//! reaches it first or where it is written `pg_catalog.<name>`, whatever
//! relation of that name another schema holds. With a table
//! `s.int4range`, SPG read `'[1,3)'::pg_catalog.int4range`, and
//! `'[1,3)'::int4range` under `search_path = pg_catalog, s`, as the
//! table's row type and refused the range as a malformed record. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const MALFORMED_RANGE: &str = "ERROR:  22P02: malformed record literal: \"[1,3)\"";

fn all(e: &mut Engine, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(run(e, sql), *want, "{sql}");
    }
}

fn shadowed(e: &mut Engine) {
    all(
        e,
        &[
            ("CREATE SCHEMA s", ""),
            ("CREATE TABLE s.int4range (a int)", ""),
            ("CREATE TABLE s.float8 (a int)", ""),
            ("CREATE TABLE s.point (a int)", ""),
            ("CREATE TABLE s.inet (a int)", ""),
        ],
    );
}

#[test]
fn a_built_in_written_with_pg_catalog_is_the_built_in() {
    let mut e = Engine::new();
    shadowed(&mut e);
    all(
        &mut e,
        &[
            ("SET search_path = s, pg_catalog", ""),
            ("SELECT '[1,3)'::int4range", MALFORMED_RANGE),
            ("SELECT pg_typeof('(1)'::int4range)", "int4range"),
            ("SELECT '[1,3)'::pg_catalog.int4range", "[1,3)"),
            (
                "SELECT pg_typeof('[1,3)'::pg_catalog.int4range)",
                "pg_catalog.int4range",
            ),
            (
                "SELECT pg_typeof(CAST('[1,3)' AS pg_catalog.int4range))",
                "pg_catalog.int4range",
            ),
            (
                "SELECT pg_typeof('1.5'::pg_catalog.float8)",
                "double precision",
            ),
            (
                "SELECT pg_typeof('(1,2)'::pg_catalog.point)",
                "pg_catalog.point",
            ),
            (
                "SELECT pg_typeof('1.2.3.4'::pg_catalog.inet)",
                "pg_catalog.inet",
            ),
            (
                "CREATE FUNCTION f2(x pg_catalog.int4range) RETURNS pg_catalog.int4range \
                 LANGUAGE sql AS 'SELECT x'",
                "",
            ),
            ("SELECT f2('[1,3)')", "[1,3)"),
            (
                "CREATE VIEW public.v4 AS \
                 SELECT '[1,3)'::pg_catalog.int4range AS r, '(1)'::int4range AS q",
                "",
            ),
            (
                "SELECT pg_typeof(r), pg_typeof(q) FROM public.v4",
                "pg_catalog.int4range|int4range",
            ),
            ("SET search_path = pg_catalog, s", ""),
            (
                "SELECT pg_typeof(r), pg_typeof(q) FROM public.v4",
                "int4range|s.int4range",
            ),
        ],
    );
}

#[test]
fn a_built_in_the_path_reaches_first_is_the_built_in() {
    let mut e = Engine::new();
    shadowed(&mut e);
    for path in ["pg_catalog, s", "s"] {
        all(
            &mut e,
            &[
                (&format!("SET search_path = {path}"), ""),
                ("SELECT '[1,3)'::int4range", "[1,3)"),
                (
                    "SELECT pg_typeof('[1,3)'::int4range), pg_typeof('1.5'::float8)",
                    "int4range|double precision",
                ),
                ("SELECT pg_typeof('(1,2)'::point)", "point"),
            ],
        );
    }
}

#[test]
fn a_table_named_as_a_built_in_keeps_its_whole_row_type() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TABLE path (a int)", ""),
            ("INSERT INTO path VALUES (1)", ""),
            ("SELECT pg_typeof('((1,2),(3,4))'::path)", "path"),
            ("SELECT pg_typeof(p) FROM path p", "public.path"),
            ("SELECT p FROM path p", "(1)"),
            ("SELECT pg_typeof((SELECT p FROM path p))::oid > 16384", "t"),
            ("SELECT 'path'::regtype::oid > 16384", "f"),
        ],
    );
}
