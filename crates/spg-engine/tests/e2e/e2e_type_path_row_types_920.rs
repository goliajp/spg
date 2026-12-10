//! 9.2.0 — a table's or view's row type shadows a built-in type of the
//! same name when the search path lists its schema before `pg_catalog`,
//! as an enum, domain, composite or range type does. With a table
//! `s.text` and `search_path = s, pg_catalog`, SPG read `text` as the
//! built-in: `'1'::text` answered `1`, and a column declared `text` was
//! the built-in. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const COLUMN_SCHEMA: &str = "SELECT n.nspname FROM pg_attribute a \
     JOIN pg_type ty ON ty.oid = a.atttypid JOIN pg_namespace n ON n.oid = ty.typnamespace \
     WHERE a.attrelid = 'public.{t}'::regclass AND a.attname = 'a'";

fn all(e: &mut Engine, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(run(e, sql), *want, "{sql}");
    }
}

// PostgreSQL adds `DETAIL:  Missing left parenthesis.`, which SPG does not send
const MALFORMED_1: &str = "ERROR:  22P02: malformed record literal: \"1\"";

#[test]
fn a_table_row_type_shadows_a_built_in_listed_after_it() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s", ""),
            ("CREATE TABLE s.text (x int)", ""),
            // pg_catalog is searched first when the path does not list it
            ("SET search_path = s, public", ""),
            ("SELECT '1'::text", "1"),
            ("CREATE TABLE public.t0 (a text)", ""),
            ("SET search_path = s, pg_catalog, public", ""),
            ("SELECT '1'::text", MALFORMED_1),
            ("SELECT CAST('1' AS text)", MALFORMED_1),
            (
                "SELECT length('abc'::text)",
                "ERROR:  22P02: malformed record literal: \"abc\"",
            ),
            ("SELECT (ROW(5)::text).x", "5"),
            ("SELECT 'abc' || 1::int4", "abc1"),
            ("SELECT '7'::integer", "7"),
            ("CREATE TABLE public.t1 (a text)", ""),
            ("INSERT INTO public.t1 VALUES (ROW(5)), ('(6)')", ""),
            ("SELECT (a).x FROM public.t1 ORDER BY 1", "5\n6"),
            ("SET search_path = pg_catalog, s, public", ""),
            ("SELECT '1'::text", "1"),
        ],
    );
    let schema = |e: &mut Engine, t: &str| run(e, &COLUMN_SCHEMA.replace("{t}", t));
    assert_eq!(schema(&mut e, "t0"), "pg_catalog");
    assert_eq!(schema(&mut e, "t1"), "s");
}

#[test]
fn a_view_row_type_shadows_a_built_in_listed_after_it() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s3", ""),
            ("CREATE VIEW s3.int8 AS SELECT 1 AS y", ""),
            ("SET search_path = s3, pg_catalog, public", ""),
            ("SELECT (ROW(1)::int8).y", "1"),
            ("SELECT NULL::bigint IS NULL", "t"),
        ],
    );
}

#[test]
fn creating_dropping_and_renaming_a_table_is_seen_by_the_next_statement() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s2", ""),
            ("SET search_path = s2, pg_catalog, public", ""),
            ("SELECT '1'::text", "1"),
            ("CREATE TABLE s2.text (x int)", ""),
            ("SELECT '1'::text", MALFORMED_1),
            ("DROP TABLE s2.text", ""),
            ("SELECT '1'::text", "1"),
            ("CREATE TABLE s2.text (x int)", ""),
            ("SELECT '1'::text", MALFORMED_1),
            ("ALTER TABLE s2.text RENAME TO t2", ""),
            ("SELECT '1'::text", "1"),
            ("ALTER TABLE s2.t2 RENAME TO text", ""),
            ("SELECT '1'::text", MALFORMED_1),
        ],
    );
}

const CHANGED: &str = "ERROR:  0A000: cached plan must not change result type";

/// A prepared statement is read again once the path binds a bare type
/// name otherwise; SPG kept the types it read at PREPARE.
#[test]
fn a_prepared_statement_is_read_again_after_the_path_changes() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s6", ""),
            ("CREATE TABLE s6.text (x int)", ""),
            ("CREATE SCHEMA s7", ""),
            ("CREATE TYPE s7.text AS ENUM ('a')", ""),
            ("SET search_path = s6, pg_catalog, public", ""),
            ("PREPARE r1 AS SELECT '( 7 )'::text AS v", ""),
            ("EXECUTE r1", "(7)"),
            ("SET search_path = public", ""),
            ("EXECUTE r1", CHANGED),
            ("PREPARE r2 AS SELECT '( 8 )'::text AS v", ""),
            ("EXECUTE r2", "( 8 )"),
            ("SET search_path = s6, pg_catalog, public", ""),
            ("EXECUTE r2", CHANGED),
            ("SET search_path = s7, pg_catalog, public", ""),
            ("PREPARE r5 AS SELECT 'a'::text AS v", ""),
            ("EXECUTE r5", "a"),
            ("SET search_path = public", ""),
            ("EXECUTE r5", CHANGED),
            // the result keeps its type: the body read under the new path runs
            ("PREPARE r8 AS SELECT ('a'::text)::pg_catalog.text AS v", ""),
            ("EXECUTE r8", "a"),
            ("SET search_path = s6, pg_catalog, public", ""),
            (
                "EXECUTE r8",
                "ERROR:  22P02: malformed record literal: \"a\"",
            ),
            ("SET search_path = s7, pg_catalog, public", ""),
            ("EXECUTE r8", "a"),
            ("PREPARE r7 AS SELECT 'a'::text = 'a'::text AS v", ""),
            ("EXECUTE r7", "t"),
            ("SET search_path = public", ""),
            ("EXECUTE r7", "t"),
        ],
    );
}

/// `::regtype` and `pg_typeof` name the type the path reaches. SPG read
/// `'pg_catalog.text'::regtype` as the user type `t4.text`, a bare
/// `'text'::regtype` as the built-in under a path that shadows it, and
/// `pg_typeof` of a value of a shadowing row type, or of a user type
/// outside public, as no type at all.
#[test]
fn regtype_and_pg_typeof_name_the_type_the_path_reaches() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA t4", ""),
            ("CREATE TYPE t4.text AS ENUM ('a')", ""),
            ("CREATE SCHEMA t2", ""),
            ("CREATE TABLE t2.int8 (x int)", ""),
            ("CREATE SCHEMA t5", ""),
            ("CREATE TABLE t5.int2 (x int)", ""),
            ("CREATE TABLE public.tq (a t5.int2)", ""),
            ("INSERT INTO public.tq VALUES (ROW(3))", ""),
            ("SET search_path = t4, public", ""),
            (
                "SELECT 'text'::regtype::oid, 'pg_catalog.text'::regtype::oid, \
                 't4.text'::regtype::oid = 'pg_catalog.text'::regtype::oid",
                "25|25|f",
            ),
            ("SET search_path = t4, pg_catalog, public", ""),
            (
                "SELECT 'text'::regtype::oid = 't4.text'::regtype::oid, \
                 'pg_catalog.text'::regtype::oid, \
                 '\"text\"'::regtype::oid = 't4.text'::regtype::oid",
                "t|25|t",
            ),
            (
                "SELECT pg_typeof('a'::text)::oid = 't4.text'::regtype::oid, \
                 pg_typeof('a'::pg_catalog.text)::oid",
                "t|25",
            ),
            ("SET search_path = t2, pg_catalog, public", ""),
            (
                "SELECT 'int8'::regtype::oid = 't2.int8'::regtype::oid, \
                 'bigint'::regtype::oid, 'pg_catalog.int8'::regtype::oid",
                "t|20|20",
            ),
            (
                "SELECT pg_typeof(NULL::int8)::oid = 't2.int8'::regtype::oid, \
                 pg_typeof(ROW(1)::int8)::oid = 't2.int8'::regtype::oid, \
                 pg_typeof(1::bigint)::oid",
                "t|t|20",
            ),
            ("SET search_path = public", ""),
            (
                "SELECT pg_typeof(a), pg_typeof(a)::oid = 't5.int2'::regtype::oid FROM public.tq",
                "t5.int2|t",
            ),
            (
                "SELECT pg_typeof(ROW(1)::t2.int8), \
                 pg_typeof(NULL::t2.int8)::oid = 't2.int8'::regtype::oid",
                "t2.int8|t",
            ),
        ],
    );
}

/// A user type or row type of a built-in's name shows bare only where the
/// path lists its schema before `pg_catalog`, and with its schema wherever
/// `pg_catalog` comes first. SPG showed a row type bare whenever its
/// relation was reachable, and an enum with its schema even where it
/// shadowed the built-in.
#[test]
fn a_type_of_a_built_in_name_shows_bare_only_where_it_shadows_it() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s", ""),
            ("CREATE TABLE s.text (x int)", ""),
            ("CREATE SCHEMA t4", ""),
            ("CREATE TYPE t4.text AS ENUM ('a')", ""),
            ("CREATE SCHEMA t5", ""),
            ("CREATE TABLE t5.int2 (x int)", ""),
            ("SET search_path = s, public", ""),
            (
                "SELECT format_type('s.text'::regtype, NULL), 's.text'::regtype",
                "s.text|s.text",
            ),
            ("SET search_path = s, pg_catalog, public", ""),
            (
                "SELECT format_type('s.text'::regtype, NULL), 's.text'::regtype",
                "text|text",
            ),
            ("SET search_path = t5, public", ""),
            (
                "SELECT 't5.int2'::regtype, format_type('t5.int2'::regtype, NULL)",
                "t5.int2|t5.int2",
            ),
            ("SET search_path = t4, public", ""),
            (
                "SELECT format_type('t4.text'::regtype, NULL), 't4.text'::regtype",
                "t4.text|t4.text",
            ),
            ("SET search_path = t4, pg_catalog, public", ""),
            ("SELECT format_type('t4.text'::regtype, NULL)", "text"),
            (
                "SELECT pg_typeof('a'::text), \
                 pg_typeof('a'::text)::oid = 't4.text'::regtype::oid",
                "text|t",
            ),
            (
                "SELECT 'a'::text + 1",
                "ERROR:  42883: operator does not exist: text + integer\nHINT:  No operator matches the \
                 given name and argument types. You might need to add explicit type casts.",
            ),
        ],
    );
}
