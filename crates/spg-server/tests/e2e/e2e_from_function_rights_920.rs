//! 9.2.0 — a function read in FROM is the role's to call, and what a view
//! reads.
//!
//! A set-returning function in FROM was asked for neither its schema's
//! USAGE nor its own EXECUTE, and `DROP FUNCTION` did not see a view that
//! reads it there, which it then left broken. Expected values are
//! PostgreSQL 18.6's for the same statements.

use crate::common::ChildGuard;
use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

const FUNCTIONS: &[&str] = &[
    "CREATE SCHEMA s",
    "CREATE TABLE t (a int)",
    "INSERT INTO t VALUES (1)",
    "CREATE TABLE sec (a int)",
    "INSERT INTO sec VALUES (41)",
    "CREATE FUNCTION s.f(int) RETURNS SETOF int LANGUAGE sql AS 'SELECT generate_series(1, $1)'",
    "CREATE FUNCTION s.g(int) RETURNS int LANGUAGE sql AS 'SELECT $1'",
    "CREATE FUNCTION s.w(int) RETURNS SETOF int LANGUAGE plpgsql \
     AS 'BEGIN RETURN NEXT $1; RETURN; END'",
    "CREATE FUNCTION s.wr(int) RETURNS SETOF int LANGUAGE sql \
     AS 'INSERT INTO public.t VALUES ($1) RETURNING a'",
    "CREATE FUNCTION pf(int) RETURNS SETOF int LANGUAGE sql AS 'SELECT generate_series(1, $1)'",
    "CREATE FUNCTION pg1(int) RETURNS int LANGUAGE sql AS 'SELECT $1'",
    "CREATE FUNCTION pwr(int) RETURNS SETOF int LANGUAGE sql \
     AS 'INSERT INTO public.t VALUES ($1) RETURNING a'",
];

#[test]
fn a_function_in_from_needs_its_schema_and_execute() {
    let (child, mut s) = start(&unique_dir());
    let _guard = ChildGuard(child);
    let s = &mut s;
    for sql in FUNCTIONS {
        ok(s, sql);
    }
    for sql in [
        "REVOKE EXECUTE ON FUNCTION pf(int), pg1(int), pwr(int) FROM PUBLIC",
        "CREATE FUNCTION si(int) RETURNS SETOF int LANGUAGE sql AS 'SELECT * FROM s.f($1)'",
        "CREATE ROLE r",
        "GRANT ALL ON t TO r",
        "SET ROLE r",
    ] {
        ok(s, sql);
    }
    for sql in [
        "SELECT * FROM s.f(2)",
        "SELECT * FROM t, s.f(t.a)",
        "SELECT * FROM t LEFT JOIN s.f(2) x ON x = a",
        "SELECT * FROM s.f(2) WITH ORDINALITY",
        "SELECT * FROM s.g(2)",
        "SELECT * FROM s.w(2)",
        "SELECT * FROM s.wr(2)",
        "SELECT * FROM si(2)",
        "SELECT s.f(2)",
    ] {
        assert_eq!(err(s, sql), "42501 permission denied for schema s", "{sql}");
    }
    for (function, sql) in [
        ("pf", "SELECT * FROM pf(2)"),
        ("pwr", "SELECT * FROM pwr(2)"),
        ("pf", "SELECT (SELECT count(*) FROM pf(2))"),
        ("pf", "WITH q AS (SELECT * FROM pf(2)) SELECT * FROM q"),
        ("pf", "SELECT * FROM ROWS FROM (pf(2), pf(1))"),
        ("pf", "INSERT INTO t SELECT * FROM pf(2)"),
        ("pf", "CREATE TEMP TABLE ct AS SELECT * FROM pf(2)"),
        ("pf", "EXPLAIN SELECT * FROM pf(2)"),
        ("pf", "UPDATE t SET a = a FROM pf(2)"),
        ("pf", "DELETE FROM t USING pf(2)"),
        ("pf", "SELECT 1 UNION SELECT * FROM pf(2)"),
        ("pg1", "SELECT * FROM generate_series(1, pg1(2))"),
        ("pg1", "SELECT a FROM t LIMIT pg1(1)"),
        ("pg1", "SELECT DISTINCT ON (pg1(a)) a FROM t"),
        ("pg1", "SELECT count(*) FROM t JOIN t t2 ON pg1(t.a) = 1"),
    ] {
        assert_eq!(
            err(s, sql),
            format!("42501 permission denied for function {function}"),
            "{sql}"
        );
    }
    assert_eq!(
        err(s, "EXPLAIN SELECT * FROM sec"),
        "42501 permission denied for table sec"
    );
    ok(s, "RESET ROLE");
    // one of several taking as many arguments, told by their types
    for sql in [
        "CREATE FUNCTION pwr(text) RETURNS SETOF int LANGUAGE sql AS 'SELECT 1'",
        "CREATE FUNCTION pf(text) RETURNS SETOF int LANGUAGE sql AS 'SELECT 1'",
        "SET ROLE r",
    ] {
        ok(s, sql);
    }
    for function in ["pwr", "pf"] {
        assert_eq!(
            err(s, &format!("SELECT * FROM {function}(2)")),
            format!("42501 permission denied for function {function}")
        );
        assert_eq!(
            err(s, &format!("INSERT INTO t SELECT * FROM {function}(2)")),
            format!("42501 permission denied for function {function}")
        );
    }
    ok(s, "INSERT INTO t SELECT * FROM pwr('2'::text)");
    ok(s, "RESET ROLE");
    assert_eq!(one(s, "SELECT a FROM t"), "1,1");
    ok(s, "INSERT INTO t SELECT * FROM pwr(5)");
    assert_eq!(one(s, "SELECT a FROM t"), "1,1,5,5");
}

/// A view's body uses the schema its maker had, and a SECURITY DEFINER
/// body runs as the function's owner.
#[test]
fn a_view_and_a_definer_function_reach_what_their_caller_may_not() {
    let (child, mut s) = start(&unique_dir());
    let _guard = ChildGuard(child);
    let s = &mut s;
    for sql in FUNCTIONS {
        ok(s, sql);
    }
    for (name, head, body) in [
        ("d1", "SETOF int LANGUAGE sql", "SELECT * FROM s.f($1)"),
        (
            "d2",
            "SETOF int LANGUAGE plpgsql",
            "BEGIN RETURN QUERY SELECT * FROM s.f($1); END",
        ),
        ("d3", "int LANGUAGE sql", "SELECT max(x) FROM s.f($1) x"),
        (
            "d4",
            "int LANGUAGE plpgsql",
            "DECLARE r int; BEGIN SELECT max(x) INTO r FROM s.f($1) x; RETURN r; END",
        ),
        ("d5", "SETOF int LANGUAGE sql", "SELECT s.g(a) FROM sec"),
        ("d6", "int LANGUAGE sql", "SELECT s.g($1)"),
        ("d7", "int LANGUAGE plpgsql", "BEGIN RETURN s.g($1); END"),
        (
            "d8",
            "int LANGUAGE plpgsql",
            "DECLARE r int; BEGIN SELECT a INTO r FROM sec; RETURN r; END",
        ),
    ] {
        ok(
            s,
            &format!("CREATE FUNCTION {name}(int) RETURNS {head} SECURITY DEFINER AS '{body}'"),
        );
    }
    for sql in [
        "CREATE FUNCTION d9(int, int) RETURNS int LANGUAGE sql SECURITY DEFINER \
         AS 'SELECT max(x) + $2 FROM s.f($1) x'",
        "CREATE OPERATOR === (FUNCTION = d9, LEFTARG = int, RIGHTARG = int)",
        "CREATE AGGREGATE ag(int) (sfunc = d9, stype = int, initcond = '1')",
        "REVOKE EXECUTE ON FUNCTION pf(int), pg1(int) FROM PUBLIC",
        "CREATE VIEW v1 AS SELECT * FROM s.f(2)",
        "CREATE VIEW v2 AS SELECT s.g(2)",
        "CREATE VIEW v3 AS SELECT s.g(a) FROM sec",
        "CREATE VIEW v4 AS SELECT * FROM pf(2)",
        "CREATE VIEW v5 AS SELECT pg1(2)",
        "CREATE FUNCTION i1(int) RETURNS SETOF int LANGUAGE sql AS 'SELECT * FROM s.f($1)'",
        "CREATE FUNCTION i2(int) RETURNS int LANGUAGE plpgsql AS 'BEGIN RETURN s.g($1); END'",
        "CREATE FUNCTION i3(int) RETURNS int LANGUAGE sql AS 'SELECT max(x) FROM s.f($1) x'",
        "CREATE VIEW w1 AS SELECT * FROM i1(2)",
        "CREATE VIEW w2 AS SELECT i2(a) FROM t",
        "CREATE VIEW w3 AS SELECT i3(2)",
        "CREATE ROLE r",
        "GRANT SELECT ON v1, v2, v3, v4, v5, w1, w2, w3 TO r",
        "SET ROLE r",
    ] {
        ok(s, sql);
    }
    for (sql, want) in [
        ("SELECT * FROM d1(2)", "1,2"),
        ("SELECT d1(2)", "1,2"),
        ("SELECT * FROM d2(2)", "1,2"),
        ("SELECT d3(2)", "2"),
        ("SELECT * FROM d3(2)", "2"),
        ("SELECT d4(2)", "2"),
        ("SELECT * FROM d5(2)", "41"),
        ("SELECT d6(3)", "3"),
        ("SELECT d7(3)", "3"),
        ("SELECT d8(3)", "41"),
        ("SELECT 3 === 4", "7"),
        ("SELECT ag(x) FROM generate_series(1, 3) x", "7"),
        ("SELECT * FROM v1", "1,2"),
        ("SELECT * FROM v2", "2"),
        ("SELECT * FROM v3", "41"),
        ("SELECT current_user", "r"),
    ] {
        assert_eq!(one(s, sql), want, "{sql}");
    }
    for (sql, function) in [("SELECT * FROM v4", "pf"), ("SELECT * FROM v5", "pg1")] {
        assert_eq!(
            err(s, sql),
            format!("42501 permission denied for function {function}")
        );
    }
    // the body of a function the view calls is the reader's again
    for view in ["w1", "w2", "w3"] {
        assert_eq!(
            err(s, &format!("SELECT * FROM {view}")),
            "42501 permission denied for schema s",
            "{view}"
        );
    }
    ok(s, "CREATE TEMP TABLE tt AS SELECT * FROM v1");
    assert_eq!(one(s, "SELECT * FROM tt"), "1,2");
}

/// The view keeps the function, whatever the search path finds or the
/// function is called later.
#[test]
fn a_view_keeps_the_function_it_reads_in_from() {
    let (child, mut s) = start(&unique_dir());
    let _guard = ChildGuard(child);
    let s = &mut s;
    for sql in FUNCTIONS {
        ok(s, sql);
    }
    for sql in [
        "SET search_path = s",
        "CREATE VIEW s.v AS SELECT * FROM f(2)",
        "SET search_path = public",
        "CREATE VIEW v AS SELECT * FROM pf(2)",
    ] {
        ok(s, sql);
    }
    assert_eq!(one(s, "SELECT * FROM s.v"), "1,2");
    ok(s, "ALTER FUNCTION pf(int) RENAME TO pf2");
    assert_eq!(one(s, "SELECT * FROM v"), "1,2");
    ok(s, "ALTER FUNCTION s.f(int) SET SCHEMA public");
    assert_eq!(one(s, "SELECT * FROM s.v"), "1,2");
}

#[test]
fn a_function_a_view_reads_in_from_is_not_dropped_from_under_it() {
    let (child, mut s) = start(&unique_dir());
    let _guard = ChildGuard(child);
    let s = &mut s;
    for sql in FUNCTIONS {
        ok(s, sql);
    }
    ok(
        s,
        "CREATE AGGREGATE s.ag(int) (sfunc = int4pl, stype = int, initcond = '0')",
    );
    for (dropped, body) in [
        ("FUNCTION s.f", "SELECT * FROM s.f(2)"),
        ("FUNCTION pf", "SELECT * FROM pf(2)"),
        ("FUNCTION pf", "SELECT a FROM t, LATERAL pf(t.a)"),
        ("FUNCTION pf", "SELECT (SELECT count(*) FROM pf(2))"),
        (
            "FUNCTION pf",
            "WITH q AS (SELECT * FROM pf(2)) SELECT * FROM q",
        ),
        ("FUNCTION pf", "SELECT * FROM (SELECT * FROM pf(2)) q"),
        ("FUNCTION s.g", "SELECT * FROM generate_series(1, s.g(2))"),
        ("FUNCTION s.g", "SELECT * FROM s.g(1)"),
        ("FUNCTION s.g", "SELECT DISTINCT ON (s.g(a)) a FROM t"),
        (
            "FUNCTION s.g",
            "SELECT t.a FROM t JOIN t t2 ON s.g(t.a) = 1",
        ),
        ("AGGREGATE s.ag", "SELECT * FROM (SELECT s.ag(a) FROM t) q"),
    ] {
        let name = dropped.split(' ').nth(1).unwrap();
        for kind in ["VIEW", "MATERIALIZED VIEW"] {
            ok(s, &format!("CREATE {kind} v AS {body}"));
            assert_eq!(
                err_detail(s, &format!("DROP {dropped}(int)")),
                (
                    format!(
                        "2BP01 cannot drop function {name}(integer) because other objects depend \
                         on it"
                    ),
                    format!(
                        "{} v depends on function {name}(integer)",
                        kind.to_lowercase()
                    )
                ),
                "{kind} {body}"
            );
            ok(s, &format!("DROP {kind} v"));
        }
    }
    ok(s, "CREATE VIEW v AS SELECT a FROM t LIMIT s.g(3)");
    assert_eq!(
        err_detail(s, "DROP FUNCTION s.g(int)").1,
        "view v depends on function s.g(integer)"
    );
    ok(s, "DROP VIEW v");
    for sql in [
        "CREATE VIEW v AS SELECT * FROM s.f(2)",
        "CREATE VIEW v2 AS SELECT * FROM v",
        "DROP FUNCTION s.f(int) CASCADE",
    ] {
        ok(s, sql);
    }
    assert_eq!(
        err(s, "SELECT * FROM v2"),
        "42P01 relation \"v2\" does not exist"
    );
}
