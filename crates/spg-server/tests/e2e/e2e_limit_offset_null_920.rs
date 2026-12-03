//! 9.2.0 — a LIMIT or OFFSET that is not a constant is evaluated wherever
//! the statement it is in runs: a NULL is no limit, a subquery its value,
//! and one that fails leaves the session usable. A plain SELECT reached
//! its executor with the clause unread, which ended the connection in a
//! debug build and returned every row in a release one. The answers are
//! PostgreSQL 18.6's.

use crate::common::ChildGuard;
use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_row_count_is_evaluated_before_a_plain_select_runs() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    ok(&mut s, "CREATE TABLE t (id int PRIMARY KEY)");
    ok(&mut s, "INSERT INTO t SELECT generate_series(1, 5)");
    for (tail, want) in [
        ("OFFSET NULL", "1,2,3,4,5"),
        ("LIMIT ALL OFFSET NULL", "1,2,3,4,5"),
        ("LIMIT NULL OFFSET NULL", "1,2,3,4,5"),
        ("LIMIT 2 OFFSET NULL", "1,2"),
        ("LIMIT 99999999999", "1,2,3,4,5"),
        ("OFFSET (SELECT NULL::int)", "1,2,3,4,5"),
        ("LIMIT (SELECT 4)", "1,2,3,4"),
        ("LIMIT (SELECT 2) OFFSET (SELECT 1)", "2,3"),
        ("LIMIT greatest(2, 3) OFFSET least(1, 2)", "2,3,4"),
        ("FETCH FIRST (SELECT 2) ROWS ONLY", "1,2"),
        ("LIMIT (SELECT count(*) FROM t WHERE id < 3)", "1,2"),
    ] {
        for from in ["t", "generate_series(1, 5) id", "t a JOIN t b USING (id)"] {
            let sql = format!("SELECT id FROM {from} ORDER BY id {tail}");
            assert_eq!(one(&mut s, &sql), want, "{sql}");
        }
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT id FROM t ORDER BY id LIMIT (SELECT 2) FOR UPDATE"
        ),
        "1,2"
    );
    assert_eq!(one(&mut s, "SELECT 1 LIMIT (SELECT 4)"), "1");
    assert_eq!(one(&mut s, "SELECT 1"), "1");
    for (tail, want) in [
        ("LIMIT (SELECT -1)", "2201W LIMIT must not be negative"),
        ("OFFSET (SELECT -1)", "2201X OFFSET must not be negative"),
        (
            "LIMIT id",
            "42P10 argument of LIMIT must not contain variables",
        ),
        (
            "LIMIT '2'::text",
            "42804 argument of LIMIT must be type bigint, not type text",
        ),
        ("LIMIT 1/(SELECT 0)", "22012 division by zero"),
        (
            "LIMIT (SELECT n FROM nosuch)",
            "42P01 relation \"nosuch\" does not exist",
        ),
    ] {
        let sql = format!("SELECT id FROM t {tail}");
        assert_eq!(err(&mut s, &sql), want, "{sql}");
        assert_eq!(one(&mut s, "SELECT 2"), "2", "after {sql}");
    }
}

#[test]
fn a_row_count_is_evaluated_in_a_nested_body() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    for sql in [
        "CREATE TABLE t (id int PRIMARY KEY)",
        "INSERT INTO t SELECT generate_series(1, 5)",
        "CREATE VIEW v AS SELECT id FROM t ORDER BY id LIMIT (SELECT 2)",
        "CREATE FUNCTION f() RETURNS SETOF int LANGUAGE sql \
         AS 'SELECT id FROM t ORDER BY id LIMIT (SELECT 2)'",
        "CREATE FUNCTION fk(k int) RETURNS SETOF int LANGUAGE sql \
         AS 'SELECT id FROM t ORDER BY id LIMIT k OFFSET NULL'",
        "CREATE TABLE c AS SELECT id FROM t ORDER BY id LIMIT (SELECT 2)",
        "PREPARE p (int, int) AS SELECT id FROM t ORDER BY id LIMIT $1 OFFSET $2",
        "PREPARE ps (int) AS SELECT id FROM t ORDER BY id LIMIT (SELECT $1)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT * FROM v", "1,2"),
        ("SELECT * FROM v LIMIT (SELECT 1)", "1"),
        ("SELECT * FROM f()", "1,2"),
        ("SELECT * FROM fk(3)", "1,2,3"),
        ("SELECT * FROM c", "1,2"),
        ("EXECUTE p (2, NULL)", "1,2"),
        ("EXECUTE p (NULL, 3)", "4,5"),
        ("EXECUTE ps (3)", "1,2,3"),
        ("EXECUTE ps (NULL)", "1,2,3,4,5"),
        (
            "SELECT * FROM (SELECT id FROM t ORDER BY id OFFSET NULL) q LIMIT 2",
            "1,2",
        ),
        (
            "SELECT id FROM t WHERE id IN (SELECT id FROM t ORDER BY id LIMIT (SELECT 2)) ORDER BY 1",
            "1,2",
        ),
        (
            "WITH w AS (SELECT id FROM t ORDER BY id LIMIT (SELECT 2)) SELECT * FROM w",
            "1,2",
        ),
        (
            "WITH w AS (SELECT 2 AS n) SELECT id FROM t ORDER BY id LIMIT (SELECT n FROM w)",
            "1,2",
        ),
        (
            "SELECT id FROM t UNION ALL SELECT id FROM t ORDER BY 1 LIMIT (SELECT 3)",
            "1,1,2",
        ),
        ("SELECT EXISTS (SELECT 1 FROM t LIMIT (SELECT 0))", "f"),
        (
            "SELECT * FROM generate_series(1, \
             (SELECT count(*) FROM (SELECT 1 FROM t LIMIT (SELECT 2)) q)) g",
            "1,2",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
}

#[test]
fn a_nested_row_count_reads_the_row_around_it() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    ok(&mut s, "CREATE TABLE t (id int PRIMARY KEY)");
    ok(&mut s, "INSERT INTO t SELECT generate_series(1, 4)");
    assert_eq!(
        ok(
            &mut s,
            "SELECT a.id, (SELECT b.id FROM t b ORDER BY b.id OFFSET a.id LIMIT 1) IS NULL, \
             (SELECT b.id FROM t b ORDER BY b.id OFFSET a.id - 1 LIMIT 1) FROM t a ORDER BY a.id"
        ),
        ["1|f|1", "2|f|2", "3|f|3", "4|t|4"]
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT a.id, x.id FROM t a, LATERAL (SELECT id FROM t b ORDER BY id LIMIT a.id) x \
             WHERE a.id < 3 ORDER BY 1, 2"
        ),
        "1|1,2|1,2|2"
    );
}

#[test]
fn a_row_count_is_evaluated_once_per_row_it_reads() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    ok(&mut s, "CREATE SEQUENCE lq");
    ok(&mut s, "CREATE TABLE t (id int PRIMARY KEY)");
    ok(&mut s, "INSERT INTO t SELECT generate_series(1, 5)");
    for (sql, want) in [
        (
            "WITH w AS MATERIALIZED (SELECT 2 AS n) \
             SELECT t.id, n FROM t, w ORDER BY 1 LIMIT (SELECT n FROM w)",
            "1|2,2|2",
        ),
        (
            "WITH RECURSIVE w AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM w WHERE n < 3) \
             SELECT id FROM t ORDER BY 1 LIMIT (SELECT max(n) FROM w)",
            "1,2,3",
        ),
        (
            "SELECT a.id, x.g FROM t a, \
             LATERAL (SELECT g FROM generate_series(1, 5) g ORDER BY g LIMIT a.id) x \
             WHERE a.id < 3 ORDER BY 1, 2",
            "1|1,2|1,2|2",
        ),
        (
            "SELECT a.id, x.g FROM t a, \
             LATERAL (SELECT g FROM (VALUES (1), (2), (3)) v(g) ORDER BY g OFFSET a.id) x \
             WHERE a.id < 3 ORDER BY 1, 2",
            "1|2,1|3,2|3",
        ),
        (
            "SELECT (SELECT count(*) FROM (SELECT 1 FROM t b LIMIT a.id) q) FROM t a ORDER BY a.id",
            "1,2,3,4,5",
        ),
        (
            "SELECT EXISTS (SELECT 1 FROM t b OFFSET a.id + 2) FROM t a ORDER BY a.id",
            "t,t,f,f,f",
        ),
        (
            "SELECT array(SELECT b.id FROM t b ORDER BY b.id LIMIT a.id) FROM t a \
             WHERE a.id < 4 ORDER BY a.id",
            "{1},{1,2},{1,2,3}",
        ),
        (
            "SELECT array(SELECT b.id FROM t b ORDER BY b.id LIMIT (SELECT a.id)) FROM t a \
             WHERE a.id < 4 ORDER BY a.id",
            "{1},{1,2},{1,2,3}",
        ),
        (
            "SELECT * FROM generate_series(1, \
             (SELECT id FROM t ORDER BY id DESC LIMIT (SELECT 1) OFFSET (SELECT 3))) g",
            "1,2",
        ),
        (
            "SELECT * FROM unnest(array(SELECT id FROM t ORDER BY id LIMIT (SELECT 2))) g",
            "1,2",
        ),
        (
            "SELECT (SELECT count(*) FROM (SELECT 1 FROM t UNION ALL \
             (SELECT 1 FROM t LIMIT (SELECT 2))) q)",
            "7",
        ),
        (
            "(SELECT id FROM t ORDER BY id LIMIT (SELECT 2)) UNION ALL \
             (SELECT id FROM t ORDER BY id DESC LIMIT (SELECT 1))",
            "1,2,5",
        ),
        // the count reads a WITH query, which runs once
        (
            "WITH c AS MATERIALIZED (SELECT nextval('lq') AS n) SELECT id FROM t ORDER BY id \
             LIMIT (SELECT n FROM c)",
            "1",
        ),
        ("SELECT last_value FROM lq", "1"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
}

#[test]
fn a_row_count_is_evaluated_in_a_stored_or_writing_body() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    for sql in [
        "CREATE TABLE t (id int PRIMARY KEY)",
        "INSERT INTO t SELECT generate_series(1, 5)",
        "CREATE VIEW v1 AS SELECT id FROM t ORDER BY id LIMIT (SELECT 3)",
        "CREATE VIEW v2 AS SELECT id FROM v1 ORDER BY id LIMIT (SELECT 2) OFFSET (SELECT 1)",
        "CREATE VIEW vo AS SELECT id FROM t ORDER BY id OFFSET (SELECT 3)",
        "CREATE VIEW vo2 AS SELECT id FROM vo ORDER BY id OFFSET (SELECT 1)",
        "CREATE MATERIALIZED VIEW m AS SELECT id FROM t ORDER BY id \
         LIMIT (SELECT 2) OFFSET (SELECT 1)",
        "CREATE MATERIALIZED VIEW mo AS SELECT id FROM t ORDER BY id OFFSET (SELECT 3)",
        "CREATE TABLE d (id int)",
    ] {
        ok(&mut s, sql);
    }
    let stored =
        |s: &mut std::net::TcpStream| [one(s, "SELECT * FROM m"), one(s, "SELECT * FROM mo")];
    assert_eq!(one(&mut s, "SELECT * FROM v2"), "2,3");
    assert_eq!(one(&mut s, "SELECT * FROM vo2"), "5");
    assert_eq!(stored(&mut s), ["2,3", "4,5"]);
    ok(&mut s, "INSERT INTO t VALUES (0)");
    ok(&mut s, "REFRESH MATERIALIZED VIEW m");
    ok(&mut s, "REFRESH MATERIALIZED VIEW mo");
    assert_eq!(stored(&mut s), ["1,2", "3,4,5"]);
    for (sql, want) in [
        (
            "WITH x AS (INSERT INTO d SELECT id FROM t ORDER BY id LIMIT (SELECT 2) \
             RETURNING id) SELECT * FROM x ORDER BY 1",
            "0,1",
        ),
        (
            "WITH x AS (INSERT INTO d SELECT id FROM t ORDER BY id OFFSET (SELECT 4) \
             RETURNING id) SELECT * FROM x ORDER BY 1",
            "4,5",
        ),
        (
            "WITH x AS (DELETE FROM d WHERE id IN (SELECT id FROM t ORDER BY id \
             LIMIT (SELECT 1) OFFSET (SELECT 1)) RETURNING id) SELECT * FROM x ORDER BY 1",
            "1",
        ),
        (
            "WITH x AS (UPDATE d SET id = id + 100 WHERE id IN (SELECT id FROM d ORDER BY id \
             OFFSET (SELECT 2)) RETURNING id) SELECT * FROM x ORDER BY 1",
            "105",
        ),
        ("SELECT * FROM d ORDER BY 1", "0,4,105"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
}

#[test]
fn an_aggregate_of_the_rows_counted_is_refused_in_a_row_count() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    ok(&mut s, "CREATE TABLE nq (a int, b int)");
    ok(&mut s, "CREATE TABLE nr (c int)");
    ok(&mut s, "INSERT INTO nq VALUES (1, 1), (2, 2)");
    ok(&mut s, "INSERT INTO nr VALUES (1)");
    let agg = |clause| format!("42803 aggregate functions are not allowed in {clause}");
    let var = |clause| format!("42P10 argument of {clause} must not contain variables");
    for (tail, want) in [
        ("LIMIT (SELECT count(nq.b) FROM nr)", agg("LIMIT")),
        ("OFFSET (SELECT count(nq.b) FROM nr)", agg("OFFSET")),
        (
            "FETCH FIRST (SELECT count(nq.b) FROM nr) ROWS ONLY",
            agg("LIMIT"),
        ),
        ("LIMIT (SELECT count(nq.b) + nq.a FROM nr)", agg("LIMIT")),
        (
            "LIMIT (SELECT (SELECT count(nq.b) FROM nr x) FROM nr)",
            agg("LIMIT"),
        ),
        (
            "LIMIT (SELECT count(nq.b) FROM nr WHERE nq.a > 0)",
            agg("LIMIT"),
        ),
        (
            "LIMIT (SELECT count(1) FILTER (WHERE nq.a > 0) FROM nr)",
            agg("LIMIT"),
        ),
        (
            "LIMIT (SELECT 1 FROM nr HAVING count(nq.b) > 0)",
            agg("LIMIT"),
        ),
        ("LIMIT count(*)", agg("LIMIT")),
        ("OFFSET count(*)", agg("OFFSET")),
        ("LIMIT (SELECT nq.b FROM nr)", var("LIMIT")),
        ("OFFSET (SELECT nq.b FROM nr)", var("OFFSET")),
        ("FETCH FIRST (SELECT nq.b FROM nr) ROWS ONLY", var("LIMIT")),
        ("LIMIT (SELECT sum(nq.b + nr.c) FROM nr)", var("LIMIT")),
        (
            "LIMIT (SELECT max(nq.b) FILTER (WHERE nr.c > 0) FROM nr)",
            var("LIMIT"),
        ),
        (
            "LIMIT (SELECT count(nq.b ORDER BY nr.c) FROM nr)",
            var("LIMIT"),
        ),
        ("LIMIT (SELECT count(nq.b) OVER () FROM nr)", var("LIMIT")),
        (
            "LIMIT (SELECT count(*) FROM nr WHERE nq.a > 0)",
            var("LIMIT"),
        ),
        // OFFSET is read first
        (
            "LIMIT (SELECT max(nq.b) FROM nr) OFFSET (SELECT count(nq.b) FROM nr)",
            agg("OFFSET"),
        ),
        ("LIMIT a OFFSET (SELECT count(nq.b) FROM nr)", agg("OFFSET")),
        ("LIMIT (SELECT count(nq.b) FROM nr) OFFSET a", var("OFFSET")),
    ] {
        let sql = format!("SELECT a FROM nq {tail}");
        assert_eq!(err(&mut s, &sql), want, "{sql}");
        assert_eq!(one(&mut s, "SELECT 2"), "2", "after {sql}");
    }
    for sql in [
        "WITH w AS (SELECT 1) SELECT a FROM nq LIMIT (SELECT count(nq.b) FROM nr)",
        "SELECT a FROM (SELECT a FROM nq LIMIT (SELECT count(nq.b) FROM nr)) s",
        "SELECT a FROM nq WHERE a IN (SELECT a FROM nq LIMIT (SELECT count(nq.b) FROM nr))",
    ] {
        assert_eq!(err(&mut s, sql), agg("LIMIT"), "{sql}");
        assert_eq!(one(&mut s, "SELECT 2"), "2", "after {sql}");
    }
    ok(&mut s, "CREATE SEQUENCE sq");
    for (sql, want) in [
        (
            "SELECT a FROM nq ORDER BY a LIMIT (SELECT count(nr.c) FROM nr)",
            "1",
        ),
        (
            "SELECT a FROM nq ORDER BY a LIMIT (SELECT count(x.b) FROM nq x WHERE x.a < 3)",
            "1,2",
        ),
        (
            "SELECT (SELECT a FROM nq ORDER BY a LIMIT (SELECT count(o.c) FROM nr)) FROM nr o",
            "1",
        ),
        // the FILTER or ORDER BY of an aggregate reads the subquery's rows: it
        // is the subquery's aggregate
        (
            "SELECT a FROM nq WHERE (SELECT max(nq.b) FILTER (WHERE nr.c > 0) FROM nr) > 0 \
             ORDER BY a",
            "1,2",
        ),
        (
            "SELECT a FROM nq WHERE (SELECT count(nq.b ORDER BY nr.c) FROM nr) > 0 ORDER BY a",
            "1,2",
        ),
        (
            "SELECT (SELECT max(nq.b) FILTER (WHERE nr.c > 0) FROM nr) FROM nq ORDER BY 1",
            "1,2",
        ),
        // OFFSET takes its value first
        (
            "SELECT a FROM nq ORDER BY a \
             LIMIT (SELECT nextval('sq')) OFFSET (SELECT nextval('sq'))",
            "2",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
}
