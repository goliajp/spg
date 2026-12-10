//! 9.2.0 — a type name the grammar spells with a keyword (`numeric`,
//! `int`, `interval`) is the built-in whatever user types of that name the
//! search path reaches first; only the quoted spelling (`"numeric"`) is
//! looked up on the path. With an enum `s.numeric` and
//! `search_path = s, pg_catalog`, SPG read `'1.5'::numeric` as the enum.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn all(e: &mut Engine, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(run(e, sql), *want, "{sql}");
    }
}

fn shadowing_schema(e: &mut Engine) {
    all(
        e,
        &[
            ("CREATE SCHEMA s", ""),
            ("CREATE TYPE s.numeric AS ENUM ('a')", ""),
            ("CREATE TYPE s.int AS ENUM ('a')", ""),
            ("CREATE TYPE s.interval AS ENUM ('a')", ""),
            ("CREATE TYPE s.timestamp AS ENUM ('a')", ""),
            ("CREATE TYPE s.\"char\" AS ENUM ('a')", ""),
            ("CREATE TYPE s.varchar AS ENUM ('a')", ""),
            ("CREATE TYPE s.json AS ENUM ('a')", ""),
            ("SET search_path = s, pg_catalog", ""),
        ],
    );
}

#[test]
fn a_keyword_type_name_is_the_built_in_under_a_shadowing_path() {
    let mut e = Engine::new();
    shadowing_schema(&mut e);
    all(
        &mut e,
        &[
            (
                "SELECT '1.5'::numeric, pg_typeof('1.5'::numeric), \
                 pg_typeof('a'::\"numeric\"), 'a'::\"numeric\"",
                "1.5|numeric|\"numeric\"|a",
            ),
            (
                "SELECT pg_typeof(NULL::int), pg_typeof(NULL::interval), \
                 pg_typeof(NULL::timestamp), pg_typeof(NULL::char), pg_typeof(NULL::varchar), \
                 pg_typeof(NULL::json)",
                "integer|interval|timestamp without time zone|character|character varying|json",
            ),
            (
                "SELECT pg_typeof(NULL::\"int\"), pg_typeof(NULL::\"interval\"), \
                 pg_typeof(NULL::\"char\"), pg_typeof(NULL::s.varchar)",
                "\"int\"|\"interval\"|\"char\"|\"varchar\"",
            ),
            // quoted, `"char"` is the user type, not the one-byte built-in
            ("CREATE TABLE public.tc (c \"char\")", ""),
            (
                "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
                 WHERE attrelid = 'public.tc'::regclass AND attname = 'c'",
                "\"char\"",
            ),
            (
                "SELECT pg_typeof('a'::pg_catalog.\"char\")",
                "pg_catalog.\"char\"",
            ),
            ("CREATE TABLE public.t (c numeric, d int)", ""),
            (
                "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
                 WHERE attrelid = 'public.t'::regclass AND attnum > 0 ORDER BY attnum",
                "numeric\ninteger",
            ),
        ],
    );
}

#[test]
fn a_keyword_type_name_is_the_built_in_on_the_default_path() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TYPE public.numeric AS ENUM ('a')", ""),
            (
                "SELECT '1.5'::numeric, pg_typeof('1.5'::numeric), \
                 pg_typeof(NULL::\"numeric\"), pg_typeof(NULL::public.numeric)",
                "1.5|numeric|numeric|public.\"numeric\"",
            ),
        ],
    );
}

#[test]
fn a_regtype_input_reads_a_keyword_type_name_as_the_built_in() {
    let mut e = Engine::new();
    shadowing_schema(&mut e);
    all(
        &mut e,
        &[
            (
                "SELECT 'interval'::regtype::oid, 'int'::regtype::oid, \
                 'interval[]'::regtype::oid",
                "1186|23|1187",
            ),
            (
                "SELECT '\"interval\"'::regtype, \
                 '\"int\"'::regtype::oid = 's.int'::regtype::oid",
                "\"interval\"|t",
            ),
        ],
    );
}

/// A parameter type PREPARE declared with a keyword stays the built-in
/// when the statement is read again under another path.
#[test]
fn a_declared_keyword_parameter_type_stays_the_built_in() {
    let mut e = Engine::new();
    shadowing_schema(&mut e);
    all(
        &mut e,
        &[
            ("PREPARE q(int) AS SELECT $1 + 1", ""),
            ("PREPARE qi(interval) AS SELECT $1", ""),
            ("PREPARE qn(numeric) AS SELECT $1", ""),
            ("EXECUTE q(3)", "4"),
            ("SET search_path = public", ""),
            ("EXECUTE q(3)", "4"),
            ("EXECUTE qi('1 day')", "1 day"),
            ("EXECUTE qn(1.5)", "1.5"),
        ],
    );
}

/// A statement a release before 9.2.0 logged cast to a bare keyword type
/// name as to the user type of that name, and replays as it ran.
#[test]
fn an_older_release_log_reads_a_keyword_type_name_as_it_ran() {
    let mut e = Engine::new();
    e.execute("CREATE TYPE public.numeric AS ENUM ('a')")
        .unwrap();
    e.execute("CREATE TABLE t (c text)").unwrap();
    e.replay_as_older_release(true);
    let older = spg_engine::replaying_committed(|| {
        run(&mut e, "INSERT INTO t VALUES (('a'::numeric)::text)")
    });
    e.replay_as_older_release(false);
    assert!(!older.starts_with("ERROR"), "{older}");
    all(
        &mut e,
        &[
            ("SELECT c FROM t", "a"),
            (
                "SELECT ('a'::numeric)::text",
                "ERROR:  22P02: invalid input syntax for type numeric: \"a\"",
            ),
        ],
    );
}
