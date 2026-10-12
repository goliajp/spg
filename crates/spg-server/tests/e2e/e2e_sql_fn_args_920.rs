//! 9.2.0 — a SQL function's arguments are read wherever its body names
//! them, as in PostgreSQL 18.6: a FROM item's function (`unnest(v)`,
//! `generate_series(1, n)`), a JOIN, a subquery (scalar, EXISTS, IN, a row
//! comparison). A column of a SELECT's own tables hides an argument of
//! its name there. SPG bound them only in the outer SELECT's expressions:
//! `column "n" does not exist`.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn arguments_bind_everywhere_in_the_body() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t2 (y int, z int)",
        "INSERT INTO t2 VALUES (1, 10), (2, 20)",
        "CREATE TABLE t3 (w int)",
        "INSERT INTO t3 VALUES (1), (2), (3)",
        "CREATE FUNCTION nv(v int[]) RETURNS int LANGUAGE sql AS \
         'SELECT sum(x)::int FROM unnest(v) x'",
        "CREATE FUNCTION nv2(n int) RETURNS bigint LANGUAGE sql AS \
         'SELECT count(*) FROM generate_series(1, n)'",
        "CREATE FUNCTION sj(n int) RETURNS bigint LANGUAGE sql AS \
         'SELECT count(*) FROM t2 a JOIN generate_series(1, n) g ON g = a.y'",
        "CREATE FUNCTION sq(n int) RETURNS bigint LANGUAGE sql AS \
         'SELECT count(*) FROM t2 WHERE y IN (SELECT y FROM t2 WHERE z = n * 10)'",
        "CREATE FUNCTION ss(n int) RETURNS int LANGUAGE sql AS \
         'SELECT (SELECT z FROM t2 WHERE y = n)'",
        "CREATE FUNCTION se(n int) RETURNS boolean LANGUAGE sql AS \
         'SELECT EXISTS (SELECT 1 FROM t2 WHERE y = n)'",
        "CREATE FUNCTION sr(n int) RETURNS boolean LANGUAGE sql AS \
         'SELECT (1, n) IN (SELECT y, z / 10 FROM t2)'",
        "CREATE FUNCTION si(n int) RETURNS boolean LANGUAGE sql AS \
         'SELECT n IN (SELECT y FROM t2)'",
        "CREATE FUNCTION ss2(n int) RETURNS int LANGUAGE sql AS \
         'SELECT (SELECT count(*) FROM generate_series(1, n))::int'",
        "CREATE FUNCTION se2(n int) RETURNS boolean LANGUAGE sql AS \
         'SELECT EXISTS (SELECT 1 FROM generate_series(1, n) g WHERE g = 3)'",
        "CREATE FUNCTION sr2(n int) RETURNS boolean LANGUAGE sql AS \
         'SELECT (2, 2) IN (SELECT g, g FROM generate_series(1, n) g)'",
        "CREATE FUNCTION si2(n int) RETURNS boolean LANGUAGE sql AS \
         'SELECT (SELECT max(g) FROM generate_series(1, n) g) IN (SELECT y FROM t2)'",
        "CREATE FUNCTION sr3(n int) RETURNS boolean LANGUAGE sql AS \
         'SELECT ((SELECT max(g) FROM generate_series(1, n) g), 1) IN (SELECT y, 1 FROM t2)'",
        "CREATE FUNCTION sh2(y int) RETURNS bigint LANGUAGE sql AS \
         'SELECT count(*) FROM t3 WHERE w IN (SELECT y FROM t2)'",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT nv(ARRAY[1, 2, 3])", "6"),
        ("SELECT nv2(4)", "4"),
        ("SELECT sj(1)", "1"),
        ("SELECT sq(2)", "1"),
        ("SELECT ss(2)", "20"),
        ("SELECT se(2)::text || se(5)::text", "truefalse"),
        ("SELECT sr(1)::text || sr(2)::text", "truefalse"),
        ("SELECT si(2)::text || si(5)::text", "truefalse"),
        // a subquery's own FROM reads an argument only once it is bound
        ("SELECT ss2(4)", "4"),
        ("SELECT se2(2)::text || se2(3)::text", "falsetrue"),
        ("SELECT sr2(1)::text || sr2(2)::text", "falsetrue"),
        ("SELECT si2(2)::text || si2(5)::text", "truefalse"),
        ("SELECT sr3(2)::text || sr3(5)::text", "truefalse"),
        ("SELECT sh2(999)", "2"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
