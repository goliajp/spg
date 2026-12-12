//! 9.2.0 — a signature's row type where a temporary table of the same name
//! is on the path, a parameter's fields written qualified, and DISCARD
//! TEMP. `fv(r public.a)` under a temporary `a` could not be created, and
//! once created read the temporary table; `r.x` in a SQL body was refused
//! whatever the table, and read the parameter even where a FROM item was
//! named `r`; `NULL::public.a` named no type; DISCARD TEMP dropped nothing.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn all(e: &mut Engine, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(run(e, sql), *want, "{sql}");
    }
}

#[test]
fn a_public_row_type_stays_public_under_a_temporary_table() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TABLE a (x int, y text)", ""),
            ("INSERT INTO a VALUES (1, 'p')", ""),
            ("CREATE TEMP TABLE a (z text)", ""),
            ("INSERT INTO a VALUES ('temp')", ""),
            (
                "CREATE FUNCTION f(r public.a) RETURNS int LANGUAGE sql AS 'SELECT r.x'",
                "",
            ),
            (
                "CREATE FUNCTION g() RETURNS SETOF public.a LANGUAGE sql AS 'SELECT * FROM public.a'",
                "",
            ),
            (
                "CREATE FUNCTION h(r public.a[]) RETURNS int LANGUAGE sql AS 'SELECT 1'",
                "",
            ),
            ("SELECT f(t) FROM public.a t", "1"),
            (
                "SELECT f(t) FROM a t",
                "ERROR:  42883: function f(a) does not exist\nHINT:  No function matches the \
                 given name and argument types. You might need to add explicit type casts.",
            ),
            ("SELECT public.f(t) FROM public.a t", "1"),
            (
                "SELECT public.f(t) FROM a t",
                "ERROR:  42883: function public.f(a) does not exist\nHINT:  No function matches the \
                 given name and argument types. You might need to add explicit type casts.",
            ),
            ("SELECT * FROM g()", "1|p"),
            (
                "SELECT (NULL::public.a).x IS NULL, (row(1, 'p')::public.a).y, pg_typeof(NULL::public.a)",
                "t|p|public.a",
            ),
            (
                "SELECT pg_get_function_arguments('f'::regproc), pg_get_function_result('g'::regproc), \
             pg_get_function_arguments('h'::regproc)",
                "r public.a|SETOF public.a|r public.a[]",
            ),
            (
                "SELECT format_type(proargtypes[0], NULL) FROM pg_proc WHERE proname = 'f'",
                "public.a",
            ),
            ("DISCARD TEMP", ""),
            ("SELECT count(*) FROM pg_class WHERE relname = 'a'", "1"),
            (
                "SELECT pg_get_function_arguments('f'::regproc), pg_get_function_result('g'::regproc), \
             pg_get_function_arguments('h'::regproc)",
                "r a|SETOF a|r a[]",
            ),
            ("SELECT f(t) FROM a t", "1"),
            ("SELECT public.f(t) FROM a t", "1"),
            ("SELECT f(row(5, 'q')::a)", "5"),
            ("DROP FUNCTION f(a)", ""),
            ("DROP FUNCTION h(a[])", ""),
        ],
    );
}

#[test]
fn a_qualified_parameter_is_the_parameter_unless_a_relation_has_its_name() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TABLE a (x int, y text)", ""),
            ("CREATE TABLE b (x text)", ""),
            ("INSERT INTO a VALUES (1, 'p')", ""),
            ("INSERT INTO b VALUES ('bb')", ""),
            (
                "CREATE FUNCTION f(r a) RETURNS int LANGUAGE sql AS 'SELECT r.x'",
                "",
            ),
            (
                "CREATE FUNCTION g(r a) RETURNS text LANGUAGE sql AS 'SELECT r.x FROM b r'",
                "",
            ),
            (
                "CREATE FUNCTION i(r a) RETURNS text LANGUAGE sql AS 'SELECT i.r.y'",
                "",
            ),
            (
                "CREATE FUNCTION k(r a) RETURNS int LANGUAGE sql AS 'SELECT (k.r).x + r.x'",
                "",
            ),
            (
                "CREATE FUNCTION m(r a) RETURNS int LANGUAGE sql AS 'SELECT 1 FROM a WHERE r.x = 1'",
                "",
            ),
            ("SELECT f(t), g(t), i(t), k(t), m(t) FROM a t", "1|bb|p|2|1"),
            (
                "CREATE FUNCTION n(r a) RETURNS int LANGUAGE sql AS 'SELECT (SELECT r.nope)'",
                "ERROR:  42P01: missing FROM-clause entry for table \"r\"",
            ),
            (
                "CREATE FUNCTION n(r int) RETURNS int LANGUAGE sql AS 'SELECT r.x'",
                "ERROR:  42P01: missing FROM-clause entry for table \"r\"",
            ),
            (
                "CREATE FUNCTION n(r a) RETURNS int LANGUAGE sql AS 'SELECT n.r.nope'",
                "ERROR:  42P01: missing FROM-clause entry for table \"r\"",
            ),
            (
                "CREATE FUNCTION n(r anyelement) RETURNS int LANGUAGE sql AS 'SELECT r.x'",
                "",
            ),
            ("SELECT n(t) FROM a t", "1"),
        ],
    );
}

#[test]
fn discard_temp_drops_the_sessions_temporary_objects() {
    let mut e = Engine::new();
    let temp = "SELECT count(*) FROM pg_class WHERE relnamespace = pg_my_temp_schema()";
    all(
        &mut e,
        &[
            ("CREATE TABLE p (a int)", ""),
            ("CREATE TEMP TABLE t (x int)", ""),
            ("INSERT INTO t VALUES (1)", ""),
            ("CREATE INDEX ON t (x)", ""),
            ("CREATE TEMP SEQUENCE s", ""),
            ("CREATE TEMP VIEW v AS SELECT * FROM t", ""),
            (
                "CREATE FUNCTION f(r t) RETURNS int LANGUAGE sql AS 'SELECT 1'",
                "",
            ),
            (temp, "4"),
        ],
    );
    // quietly, though the table's drop reaches the function
    let _ = e.take_notices();
    assert_eq!(run(&mut e, "DISCARD TEMP"), "");
    assert!(e.take_notices().is_empty());
    all(
        &mut e,
        &[
            (temp, "0"),
            ("SELECT count(*) FROM pg_proc WHERE proname = 'f'", "0"),
            ("SELECT count(*) FROM pg_class WHERE relname = 'p'", "1"),
            ("CREATE TEMP TABLE t (y text)", ""),
            ("INSERT INTO t VALUES ('again')", ""),
            ("SELECT * FROM t", "again"),
            ("BEGIN", ""),
            (
                "DISCARD ALL",
                "ERROR:  25001: DISCARD ALL cannot run inside a transaction block",
            ),
            ("ROLLBACK", ""),
            ("DISCARD ALL", ""),
            (temp, "0"),
        ],
    );
}

#[test]
fn a_bare_row_type_is_the_temporary_table_that_hides_public() {
    let mut e = Engine::new();
    let drop = "DROP TABLE a";
    all(
        &mut e,
        &[
            ("CREATE TABLE a (x int)", ""),
            ("INSERT INTO a VALUES (7)", ""),
            ("CREATE TEMP TABLE a (z text)", ""),
            ("INSERT INTO a VALUES ('tmp')", ""),
            (
                "CREATE FUNCTION f(r a) RETURNS text LANGUAGE sql AS 'SELECT r.z'",
                "",
            ),
            ("SELECT pg_get_function_arguments('f'::regproc)", "r a"),
            (
                "SELECT (SELECT relpersistence FROM pg_class WHERE reltype = p.proargtypes[0]) \
             FROM pg_proc p WHERE proname = 'f'",
                "t",
            ),
            ("SELECT f(t) FROM a t", "tmp"),
            ("SELECT public.f(t) FROM a t", "tmp"),
            ("SELECT public.f(t) FROM pg_temp.a t", "tmp"),
            (
                "SELECT public.f(t) FROM public.a t",
                "ERROR:  42883: function public.f(public.a) does not exist\nHINT:  No function \
             matches the given name and argument types. You might need to add explicit type casts.",
            ),
            (
                "SELECT f(t) FROM public.a t",
                "ERROR:  42883: function f(public.a) does not exist\nHINT:  No function matches \
             the given name and argument types. You might need to add explicit type casts.",
            ),
            (
                drop,
                "ERROR:  2BP01: cannot drop table a because other objects depend on it\nDETAIL:  \
             function f(a) depends on type a\nHINT:  Use DROP ... CASCADE to drop the dependent \
             objects too.",
            ),
        ],
    );
}
