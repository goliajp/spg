//! 9.2.0 — a subquery names the outer query's row as a whole.
//!
//! `SELECT (SELECT t87) FROM t87` reads the outer row of `t87`, as any
//! other outer column; SPG refused the name as a column that does not
//! exist, before any row was read when the subquery had a FROM of its
//! own, and the value it would have read carried no row type to take a
//! field from. A name the subquery's own FROM gives is that item's row,
//! not the outer one. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_subquery_reads_the_outer_row_by_its_name() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t87 (a int, b text)",
        "INSERT INTO t87 VALUES (1, 'x'), (2, 'y')",
        "CREATE TABLE t2 (q int)",
        "INSERT INTO t2 VALUES (7)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, rows) in [
        (
            "SELECT (SELECT t87) FROM t87 ORDER BY a",
            &["(1,x)", "(2,y)"][..],
        ),
        (
            "SELECT (SELECT o) FROM t87 o ORDER BY a",
            &["(1,x)", "(2,y)"],
        ),
        (
            "SELECT (SELECT o FROM t2) FROM t87 o ORDER BY a",
            &["(1,x)", "(2,y)"],
        ),
        (
            "SELECT (SELECT t87 FROM t2 LIMIT 1) FROM t87 ORDER BY a",
            &["(1,x)", "(2,y)"],
        ),
        (
            "SELECT (SELECT t87 FROM t2 WHERE q > 0) FROM t87 ORDER BY a",
            &["(1,x)", "(2,y)"],
        ),
        // the subquery's own item of the name is its own row
        (
            "SELECT (SELECT x FROM t2 x) FROM t87 x ORDER BY a",
            &["(7)", "(7)"],
        ),
        (
            "SELECT a FROM t87 WHERE (SELECT t87) = ROW(2, 'y')::t87",
            &["2"],
        ),
        (
            "SELECT a FROM t87 WHERE (SELECT t87 FROM t2) IS NOT NULL ORDER BY a",
            &["1", "2"],
        ),
        ("SELECT (SELECT (t87).b) FROM t87 ORDER BY a", &["x", "y"]),
        (
            "SELECT (SELECT (t87).a + q FROM t2) FROM t87 ORDER BY a",
            &["8", "9"],
        ),
        (
            "SELECT EXISTS (SELECT t87 FROM t2) FROM t87 ORDER BY a",
            &["t", "t"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), rows, "{sql}");
    }
    assert_eq!(one(&mut s, "SELECT count(*) FROM t87"), "2");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// `pg_typeof` of a scalar subquery selecting a relation's row names that
/// row type; SPG read the value, which says only `record`.
#[test]
fn a_scalar_subquery_of_a_row_has_the_row_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t87 (a int, b text)",
        "INSERT INTO t87 VALUES (1, 'x')",
        "CREATE TABLE t2 (q int)",
        "INSERT INTO t2 VALUES (7)",
        "CREATE TABLE t3 (c t87)",
        "INSERT INTO t3 VALUES (ROW(1, 'x'))",
    ] {
        ok(&mut s, sql);
    }
    for (sql, ty) in [
        // the subquery's own column of a row type, not the outer item `c`
        ("SELECT pg_typeof((SELECT c FROM t3)) FROM t2 c", "t87"),
        ("SELECT pg_typeof((SELECT ROW(1,'x')::t87))", "t87"),
        ("SELECT pg_typeof((SELECT t87)) FROM t87", "t87"),
        ("SELECT pg_typeof((SELECT t87 FROM t2)) FROM t87", "t87"),
        ("SELECT pg_typeof((SELECT x FROM t2 x)) FROM t87 x", "t2"),
        (
            "SELECT pg_typeof((SELECT q FROM t2 q2)) FROM t87 q",
            "integer",
        ),
        ("SELECT pg_typeof((SELECT a FROM t87))", "integer"),
        ("SELECT pg_typeof((SELECT ROW(1)))", "record"),
    ] {
        assert_eq!(one(&mut s, sql), ty, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
