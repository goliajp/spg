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
