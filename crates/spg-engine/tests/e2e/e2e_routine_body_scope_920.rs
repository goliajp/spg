//! 9.2.0 — a SQL-standard routine body (`RETURN …`, `BEGIN ATOMIC … END`)
//! binds the relations it names when it is made, as PostgreSQL 18.6 keeps
//! it parsed: a FROM item naming a WITH query in scope is no relation, at
//! any depth and under a data-modifying WITH; a renamed table is read where
//! the body named it, its column qualifiers with it, while a WITH query of
//! the old name and an alias are left. A body a release before 9.2.0 made
//! keeps the old reading: no rename of a table, function or type reaches
//! it. Expected values are PostgreSQL 18.6's.

use crate::harness_920::check;
use spg_engine::{Engine, QueryResult};

#[test]
fn a_with_query_is_not_bound_to_a_table_of_its_name() {
    check(&[
        ("CREATE SCHEMA s1", "CREATE SCHEMA"),
        ("CREATE TABLE s1.t(x int)", "CREATE TABLE"),
        ("INSERT INTO s1.t VALUES (1),(2),(3)", "INSERT 0 3"),
        ("CREATE TABLE t(v int)", "CREATE TABLE"),
        ("INSERT INTO t VALUES (10),(20)", "INSERT 0 2"),
        ("SET search_path = s1, public", "SET"),
        (
            "CREATE FUNCTION public.f1() RETURNS bigint LANGUAGE sql BEGIN ATOMIC \
             WITH t AS (SELECT 1 AS x) SELECT count(*) FROM t; END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION public.f2() RETURNS bigint LANGUAGE sql \
             RETURN (WITH t AS (SELECT 1 AS x) SELECT count(*) FROM t)",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION public.f3() RETURNS bigint LANGUAGE sql RETURN (SELECT \
             (WITH t AS (SELECT 1 AS x, 2 AS y) SELECT count(*) FROM t) + (SELECT count(*) FROM t))",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION public.f4() RETURNS bigint LANGUAGE sql RETURN (WITH w AS \
             (SELECT * FROM t) SELECT count(*) FROM w WHERE EXISTS \
             (WITH t AS (SELECT 5 AS x) SELECT 1 FROM t))",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION public.f5() RETURNS bigint LANGUAGE sql BEGIN ATOMIC \
             WITH RECURSIVE t(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM t WHERE n < 4) \
             SELECT count(*) FROM t; END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION public.f6() RETURNS bigint LANGUAGE sql BEGIN ATOMIC \
             WITH t AS (INSERT INTO s1.t VALUES (7) RETURNING x) SELECT count(*) FROM t; END",
            "CREATE FUNCTION",
        ),
        ("RESET search_path", "RESET"),
        ("SELECT f1(), f2(), f3(), f4(), f5()", "1|1|4|3|4"),
        (
            "SELECT pg_get_function_sqlbody('f6'::regproc) LIKE '%) SELECT count(*) FROM t;%'",
            "t",
        ),
        ("SET search_path = s1, public", "SET"),
        (
            "SELECT public.f1(), public.f2(), public.f3(), public.f4(), public.f5()",
            "1|1|4|3|4",
        ),
    ]);
}

#[test]
fn a_rename_follows_the_table_and_its_qualifiers_not_a_with_query() {
    check(&[
        ("CREATE TABLE t(v int)", "CREATE TABLE"),
        ("INSERT INTO t VALUES (10),(20),(30)", "INSERT 0 3"),
        (
            "CREATE FUNCTION g() RETURNS bigint LANGUAGE sql \
             RETURN (WITH t AS (SELECT 1) SELECT count(*) FROM t)",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION g2() RETURNS int LANGUAGE sql \
             RETURN (SELECT t.v FROM t ORDER BY t.v LIMIT 1)",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION g3() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT count(*) \
             FROM t WHERE t.v > 10 AND EXISTS (SELECT 1 FROM t AS u WHERE u.v = t.v); END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION g4() RETURNS bigint LANGUAGE sql BEGIN ATOMIC \
             UPDATE t SET v = t.v + 1 WHERE t.v = 30; SELECT max(t.v) FROM t; END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION g5() RETURNS bigint LANGUAGE sql \
             RETURN (SELECT count(*) FROM t AS x WHERE x.v > 0)",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION g6() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM t, \
             (WITH t AS (SELECT 1 AS v) SELECT t.v FROM t) AS q WHERE q.v = 1 AND t.v > 0)",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION g7() RETURNS bigint LANGUAGE sql BEGIN ATOMIC \
             DELETE FROM t WHERE t.v = 999 RETURNING t.v; \
             SELECT count(*) FROM public.t WHERE public.t.v > 0; END",
            "CREATE FUNCTION",
        ),
        ("ALTER TABLE t RENAME TO t9", "ALTER TABLE"),
        ("SELECT g(), g2(), g3(), g5(), g6()", "1|10|2|3|3"),
        ("SELECT g4()", "31"),
        ("SELECT g7()", "3"),
        (
            "SELECT pg_get_function_sqlbody('g2'::regproc)",
            "RETURN (SELECT t9.v FROM t9 ORDER BY t9.v LIMIT 1)",
        ),
        ("CREATE SCHEMA s2", "CREATE SCHEMA"),
        ("ALTER TABLE t9 SET SCHEMA s2", "ALTER TABLE"),
        ("SELECT g2(), g3(), g7()", "10|2|3"),
        (
            "SELECT pg_get_function_sqlbody('g2'::regproc)",
            "RETURN (SELECT t9.v FROM s2.t9 ORDER BY t9.v LIMIT 1)",
        ),
    ]);
}

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
            .collect::<Vec<_>>()
            .join(","),
        Ok(_) => String::new(),
        Err(err) => format!("ERROR {err}"),
    }
}

/// A routine a release before 9.2.0 logged is replayed as that release
/// made it: its body as written, of no known form, which none of the
/// renames that release did not carry into a body reaches.
#[test]
fn a_body_an_older_release_made_keeps_its_names() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t1 (v int)",
        "INSERT INTO t1 VALUES (1), (2)",
        "CREATE FUNCTION h1() RETURNS int LANGUAGE sql RETURN 7",
    ] {
        e.execute(sql).unwrap();
    }
    e.replay_as_older_release(true);
    for sql in [
        "CREATE FUNCTION x1() RETURNS bigint LANGUAGE sql AS 'SELECT count(*) FROM t1'",
        "CREATE FUNCTION x3() RETURNS int LANGUAGE sql AS 'SELECT h1() + 1'",
    ] {
        e.execute(sql).unwrap();
    }
    e.replay_as_older_release(false);
    e.execute("ALTER TABLE t1 RENAME TO t1r").unwrap();
    e.execute("ALTER FUNCTION h1() RENAME TO h1r").unwrap();
    assert_eq!(
        one(
            &mut e,
            "SELECT prosrc FROM pg_proc WHERE proname IN ('x1', 'x3') ORDER BY proname"
        ),
        "SELECT count(*) FROM t1,SELECT h1() + 1"
    );
    assert!(one(&mut e, "SELECT x1()").starts_with("ERROR"));
    e.execute("CREATE TABLE t1 (v int)").unwrap();
    assert_eq!(one(&mut e, "SELECT x1()"), "0");
}

/// A relation a SQL-standard body reads holds back its DROP, which names
/// the routine; CASCADE takes the routine. A string body, and a WITH query
/// of the relation's name, hold nothing back.
#[test]
fn a_relation_a_standard_body_reads_is_held_by_it() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (v int)",
        "INSERT INTO t VALUES (1), (2)",
        "CREATE FUNCTION k2() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM t)",
        "CREATE FUNCTION k3() RETURNS bigint LANGUAGE sql AS 'SELECT count(*) FROM t'",
        "CREATE FUNCTION k4() RETURNS bigint LANGUAGE sql \
         RETURN (WITH t AS (SELECT 1) SELECT count(*) FROM t)",
        "CREATE TEMP TABLE tt (v int)",
        "CREATE FUNCTION tf() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM tt)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let refused = one(&mut e, "DROP TABLE t");
    assert!(
        refused.contains("cannot drop table t because other objects depend on it")
            && refused.contains("function k2() depends on table t")
            && !refused.contains("k3")
            && !refused.contains("k4"),
        "{refused}"
    );
    assert_eq!(one(&mut e, "SELECT k2()"), "2");
    e.execute("DROP TABLE t CASCADE").unwrap();
    let left = "SELECT string_agg(proname, ',' ORDER BY proname) FROM pg_proc \
                WHERE proname IN ('k2', 'k3', 'k4')";
    assert_eq!(one(&mut e, left), "k3,k4");
    let refused = one(&mut e, "DROP TABLE tt");
    assert!(
        refused.contains("function tf() depends on table tt"),
        "{refused}"
    );
    e.execute("DROP TABLE tt CASCADE").unwrap();
    assert_eq!(
        one(&mut e, "SELECT count(*) FROM pg_proc WHERE proname = 'tf'"),
        "0"
    );
}

/// `BEGIN ATOMIC END` is a body of no statement: `prosrc` is empty, the
/// SQL body is the two words, and a call answers nothing. A body names a
/// relation written with its schema by the relation's own name.
#[test]
fn an_empty_body_and_a_relation_written_with_its_schema() {
    check(&[
        (
            "CREATE FUNCTION e0() RETURNS void LANGUAGE sql BEGIN ATOMIC END",
            "CREATE FUNCTION",
        ),
        (
            "SELECT prosrc = '', prosqlbody IS NOT NULL, pg_get_function_sqlbody(oid) \
             FROM pg_proc WHERE proname = 'e0'",
            "t|t|BEGIN ATOMIC\nEND",
        ),
        ("SELECT e0()", ""),
        ("CREATE SCHEMA s2", "CREATE SCHEMA"),
        ("CREATE TABLE s2.t9(v int)", "CREATE TABLE"),
        ("INSERT INTO s2.t9 VALUES (5)", "INSERT 0 1"),
        (
            "CREATE FUNCTION a1() RETURNS int LANGUAGE sql AS 'SELECT t9.v FROM s2.t9'",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION a3() RETURNS int LANGUAGE sql RETURN (SELECT t9.v FROM s2.t9)",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION a4() RETURNS int LANGUAGE sql \
             RETURN (SELECT v FROM s2.t9 ORDER BY t9.v)",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION a5() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT t9.v FROM s2.t9; END",
            "CREATE FUNCTION",
        ),
        ("SELECT a1(), a3(), a4(), a5()", "5|5|5|5"),
        ("SELECT t9.v FROM s2.t9 WHERE t9.v = 5", "5"),
    ]);
}

/// Under the empty search path pg_dump sets, the SQL body names each
/// relation with its schema, `public` too, and a WITH query bare, as
/// PostgreSQL 18.6 writes it.
#[test]
fn the_sql_body_under_an_empty_path_names_the_schema() {
    check(&[
        ("CREATE TABLE t(a int)", "CREATE TABLE"),
        (
            "CREATE FUNCTION h1() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM t)",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION h2() RETURNS void LANGUAGE sql \
             BEGIN ATOMIC INSERT INTO t VALUES (3); END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION h3() RETURNS bigint LANGUAGE sql \
             RETURN (WITH t AS (SELECT 1) SELECT count(*) FROM t)",
            "CREATE FUNCTION",
        ),
        ("SET search_path = ''", "SET"),
        (
            "SELECT pg_get_function_sqlbody('public.h1'::regproc) LIKE '%FROM public.t)', \
             pg_get_function_sqlbody('public.h2'::regproc) LIKE '%INSERT INTO public.t %', \
             pg_get_function_sqlbody('public.h3'::regproc) LIKE '%FROM t)'",
            "t|t|t",
        ),
        ("RESET search_path", "RESET"),
        (
            "SELECT pg_get_function_sqlbody('h1'::regproc) LIKE '%FROM t)'",
            "t",
        ),
    ]);
}

/// `f.v` in `f`'s body is parameter `v` even where a column of the body's
/// table is named `v` too; SPG read it as the column and counted every
/// row. A relation the body names `f` still wins.
#[test]
fn a_parameter_qualified_by_the_routine_name_is_the_parameter() {
    check(&[
        ("CREATE TABLE t(v int, w text)", "CREATE TABLE"),
        ("INSERT INTO t VALUES (1,'a'),(2,'b')", "INSERT 0 2"),
        ("CREATE TABLE log1(x int)", "CREATE TABLE"),
        (
            "CREATE FUNCTION a9(v int) RETURNS bigint LANGUAGE sql \
             BEGIN ATOMIC SELECT count(*) FROM t WHERE t.v = a9.v; END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION a9s(v int) RETURNS bigint LANGUAGE sql \
             AS 'SELECT count(*) FROM t WHERE t.v = a9s.v'",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION a9r(v int) RETURNS bigint LANGUAGE sql \
             RETURN (SELECT count(*) FROM t WHERE t.v = a9r.v)",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION s9(v int) RETURNS SETOF int LANGUAGE sql \
             BEGIN ATOMIC SELECT t.v FROM t WHERE t.v = s9.v ORDER BY 1; END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION m9(v int) RETURNS bigint LANGUAGE sql BEGIN ATOMIC \
             SELECT count(*) FROM t WHERE t.v = m9.v; SELECT count(*) FROM t WHERE t.v = m9.v; END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION x9(int, v int) RETURNS bigint LANGUAGE sql \
             BEGIN ATOMIC SELECT count(*) FROM t WHERE t.v = x9.v AND $1 = 0; END",
            "CREATE FUNCTION",
        ),
        ("CREATE TYPE pr AS (v int, w text)", "CREATE TYPE"),
        (
            "CREATE FUNCTION r10(v pr) RETURNS bigint LANGUAGE sql \
             BEGIN ATOMIC SELECT count(*) FROM t WHERE t.w = r10.v.w; END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE PROCEDURE p9(v int) LANGUAGE sql BEGIN ATOMIC \
             INSERT INTO log1 SELECT t.v FROM t WHERE t.v = p9.v; END",
            "CREATE PROCEDURE",
        ),
        ("CREATE TABLE a9c(v int)", "CREATE TABLE"),
        ("INSERT INTO a9c VALUES (1),(1),(2)", "INSERT 0 3"),
        (
            "CREATE FUNCTION a9c(v int) RETURNS bigint LANGUAGE sql \
             BEGIN ATOMIC SELECT count(*) FROM a9c WHERE a9c.v = 1; END",
            "CREATE FUNCTION",
        ),
        ("SELECT a9(1), a9(2), a9(3)", "1|1|0"),
        ("SELECT a9s(1), a9s(3), a9r(1), a9r(3)", "1|0|1|0"),
        ("SELECT * FROM s9(2)", "2"),
        ("SELECT m9(1), m9(7), x9(0, 1), x9(1, 1)", "1|0|1|0"),
        ("SELECT r10(ROW(1,'a')::pr), r10(ROW(5,'q')::pr)", "1|0"),
        ("SELECT a9c(2)", "2"),
        ("CALL p9(2)", "CALL"),
        ("SELECT x FROM log1", "2"),
        ("SET search_path = ''", "SET"),
        ("SELECT public.a9(1), public.a9r(2)", "1|1"),
        ("RESET search_path", "RESET"),
    ]);
}

/// A body that lists `s2.u` beside another relation reads it as `u`, as a
/// statement does; SPG's call of it said `missing FROM-clause entry for
/// table "u"`.
#[test]
fn a_body_reads_a_schema_qualified_item_of_a_list_by_its_name() {
    check(&[
        ("CREATE SCHEMA s2", "CREATE SCHEMA"),
        ("CREATE TABLE t(v int, w text)", "CREATE TABLE"),
        ("CREATE TABLE s2.u(v int)", "CREATE TABLE"),
        ("INSERT INTO t VALUES (1,'a'),(2,'b')", "INSERT 0 2"),
        ("INSERT INTO s2.u VALUES (20),(2)", "INSERT 0 2"),
        ("SET search_path = s2, public", "SET"),
        (
            "CREATE FUNCTION public.c3() RETURNS bigint LANGUAGE sql \
             BEGIN ATOMIC SELECT count(*) FROM u, public.t WHERE u.v = t.v; END",
            "CREATE FUNCTION",
        ),
        ("RESET search_path", "RESET"),
        (
            "CREATE FUNCTION c9() RETURNS SETOF int LANGUAGE sql \
             BEGIN ATOMIC SELECT u.v FROM s2.u, t WHERE u.v = t.v; END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION c11() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT count(*) \
             FROM s2.u, public.t, s2.u AS z WHERE u.v = t.v AND z.v = t.v; END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION c12() RETURNS bigint LANGUAGE sql \
             AS 'SELECT count(*) FROM t, s2.u WHERE u.v = t.v'",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION d4() RETURNS bigint LANGUAGE sql \
             AS 'SELECT count(*) FROM s2.u CROSS JOIN public.t WHERE u.v = t.v'",
            "CREATE FUNCTION",
        ),
        ("SELECT c3(), c11(), c12(), d4()", "1|1|1|1"),
        ("SELECT * FROM c9()", "2"),
        ("SET search_path = ''", "SET"),
        ("SELECT public.c3(), public.c11()", "1|1"),
        ("RESET search_path", "RESET"),
    ]);
}
