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

/// A public user type named with a keyword (`"int"`) is reached by its
/// quoted name: in a cast, a column type, a regtype input and in DDL that
/// names it.
#[test]
fn a_quoted_keyword_named_public_type_is_the_user_type() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TYPE \"int\" AS ENUM ('a')", ""),
            ("ALTER TYPE \"int\" RENAME VALUE 'a' TO 'b'", ""),
            ("COMMENT ON TYPE \"int\" IS 'c'", ""),
            ("SELECT obj_description('\"int\"'::regtype, 'pg_type')", "c"),
            ("SELECT pg_type_is_visible('\"int\"'::regtype)", "t"),
            ("CREATE TABLE t (c \"int\")", ""),
            ("INSERT INTO t VALUES ('b')", ""),
            (
                "SELECT pg_typeof(NULL::\"int\"), pg_typeof(NULL::int), 'b'::\"int\"",
                "\"int\"|integer|b",
            ),
            (
                "SELECT * FROM t WHERE c = 'zz'",
                "ERROR:  22P02: invalid input value for enum \"int\": \"zz\"",
            ),
            (
                "SELECT '\"int\"[]'::regtype, '\"numeric\"[]'::regtype, '\"int\"'::regtype",
                "\"int\"[]|numeric[]|\"int\"",
            ),
            ("DROP TABLE t", ""),
            ("DROP TYPE \"int\"", ""),
        ],
    );
}

/// DDL names a keyword-named type the path shadows the built-in with by
/// its quoted name.
#[test]
fn ddl_reaches_a_shadowing_keyword_named_type_by_its_quoted_name() {
    let mut e = Engine::new();
    shadowing_schema(&mut e);
    all(
        &mut e,
        &[
            ("SELECT '\"numeric\"[]'::regtype", "\"numeric\"[]"),
            ("ALTER TYPE \"interval\" RENAME VALUE 'a' TO 'b'", ""),
            ("SELECT 'b'::\"interval\"", "b"),
            ("DROP TYPE \"numeric\"", ""),
            (
                "SELECT count(*) FROM pg_type WHERE typname = 'numeric'",
                "1",
            ),
        ],
    );
}

/// A parameter PREPARE declared with a quoted keyword name is the user type.
#[test]
fn a_parameter_declared_with_a_quoted_keyword_name_is_the_user_type() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TYPE \"int\" AS ENUM ('a')", ""),
            ("PREPARE q(\"int\") AS SELECT $1", ""),
            ("EXECUTE q('a')", "a"),
        ],
    );
}

/// A column of a user type named with a keyword (`"int"`) is of that type,
/// not the built-in its name spells.
#[test]
fn a_column_of_a_keyword_named_type_is_the_user_type() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TYPE \"int\" AS ENUM ('a')", ""),
            ("CREATE TABLE t (c \"int\")", ""),
            ("INSERT INTO t VALUES ('a')", ""),
            (
                "SELECT c + 1 FROM t",
                "ERROR:  42883: operator does not exist: \"int\" + integer\n\
                 HINT:  No operator matches the given name and argument types. \
                 You might need to add explicit type casts.",
            ),
            ("SELECT c::text, pg_typeof(c) FROM t", "a|\"int\""),
        ],
    );
}

/// A function or view body reads a quoted keyword type name on the path,
/// as a statement does.
#[test]
fn a_body_reaches_the_user_type_of_a_quoted_keyword_name() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TYPE \"int\" AS ENUM ('a')", ""),
            (
                "CREATE FUNCTION f() RETURNS text LANGUAGE sql \
                 AS $$ SELECT 'a'::\"int\"::text $$",
                "",
            ),
            ("SELECT f()", "a"),
            (
                "CREATE FUNCTION g() RETURNS text LANGUAGE plpgsql \
                 AS $$ BEGIN RETURN 'a'::\"int\"::text; END $$",
                "",
            ),
            ("SELECT g()", "a"),
            (
                "CREATE VIEW v AS SELECT 'a'::\"int\"::text AS x, 1::int AS y",
                "",
            ),
            ("SELECT * FROM v", "a|1"),
        ],
    );
}

/// A quoted name of a pg_catalog type (`"interval"`) is the built-in under
/// the default path, which searches pg_catalog first; a user type of that
/// name in public does not take it over, in a statement or a body.
#[test]
fn a_quoted_catalog_type_name_is_the_built_in_on_the_default_path() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TYPE \"interval\" AS ENUM ('a')", ""),
            ("CREATE TYPE \"timestamp\" AS ENUM ('a')", ""),
            ("CREATE TYPE \"json\" AS ENUM ('a')", ""),
            (
                "SELECT '1 day'::\"interval\", '2020-01-02'::\"timestamp\", \
                 '{\"a\":1}'::\"json\"",
                "1 day|2020-01-02 00:00:00|{\"a\":1}",
            ),
            (
                "CREATE FUNCTION f() RETURNS text LANGUAGE sql AS $$ \
                 SELECT '1 day'::\"interval\"::text || ' ' || \
                 '2020-01-02'::\"timestamp\"::text || ' ' || '{\"a\":1}'::\"json\"::text $$",
                "",
            ),
            ("SELECT f()", "1 day 2020-01-02 00:00:00 {\"a\":1}"),
            ("SELECT 'a'::public.\"interval\"::text", "a"),
        ],
    );
}

/// The type of a `coalesce` over an enum cast by its bare name is that
/// enum wherever on the path it lives.
#[test]
fn a_bare_enum_cast_inside_coalesce_is_the_enum() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s", ""),
            ("SET search_path = s, public", ""),
            ("CREATE TYPE s.mood AS ENUM ('a')", ""),
            (
                "SELECT upper(coalesce('a'::mood, NULL))",
                "ERROR:  42883: function upper(mood) does not exist\n\
                 HINT:  No function matches the given name and argument types. \
                 You might need to add explicit type casts.",
            ),
            (
                "SELECT coalesce('a'::mood, NULL) + 1",
                "ERROR:  42883: operator does not exist: mood + integer\n\
                 HINT:  No operator matches the given name and argument types. \
                 You might need to add explicit type casts.",
            ),
        ],
    );
}

/// `pg_catalog."int"` names a type pg_catalog does not have.
#[test]
fn a_quoted_keyword_name_in_pg_catalog_does_not_exist() {
    let mut e = Engine::new();
    all(&mut e, &[("CREATE TYPE \"int\" AS ENUM ('a')", "")]);
    // the engine's error class prefix stays on this one; the server drops it
    let got = run(&mut e, "SELECT 'a'::pg_catalog.\"int\"");
    assert!(
        got.starts_with("ERROR:  42704: ")
            && got.ends_with(": type \"pg_catalog.int\" does not exist"),
        "{got}"
    );
}

/// `pg_catalog."timestamp"` names pg_catalog's type even where the path
/// reaches a user type of that name before pg_catalog.
#[test]
fn a_pg_catalog_quoted_catalog_type_name_is_the_built_in() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s", ""),
            ("SET search_path = s, pg_catalog", ""),
            ("CREATE TYPE s.\"timestamp\" AS ENUM ('a')", ""),
            ("CREATE TYPE s.\"interval\" AS ENUM ('a')", ""),
            ("CREATE TYPE s.\"json\" AS ENUM ('a')", ""),
            (
                "SELECT '2020-01-02'::pg_catalog.\"timestamp\"",
                "2020-01-02 00:00:00",
            ),
            ("SELECT '1 day'::pg_catalog.\"interval\"", "1 day"),
            ("SELECT '{}'::pg_catalog.\"json\"", "{}"),
        ],
    );
}

/// A body's quoted `"interval"` reaches the user type of a schema the
/// path lists before pg_catalog.
#[test]
fn a_body_reaches_a_catalog_type_name_listed_before_pg_catalog() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s", ""),
            ("CREATE TYPE s.\"interval\" AS ENUM ('a')", ""),
            ("SET search_path = s, pg_catalog", ""),
            (
                "CREATE FUNCTION f() RETURNS text LANGUAGE sql \
                 AS $$ SELECT 'a'::\"interval\"::text $$",
                "",
            ),
            ("SELECT f()", "a"),
        ],
    );
}
