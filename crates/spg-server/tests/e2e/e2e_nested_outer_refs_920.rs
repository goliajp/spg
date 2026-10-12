//! 9.2.0 — a subquery nested in one with no FROM may read the outermost
//! row by a bare name, as on PostgreSQL 18.6. The middle one was taken for
//! uncorrelated and evaluated once; its inner subquery could not be, and
//! the statement failed with "subquery reached row eval".

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_nested_subquery_reads_the_outer_row_by_a_bare_name() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (id int, v text)",
        "CREATE TABLE u (id int)",
        "CREATE TABLE u2 (k int, w int)",
        "INSERT INTO t SELECT g, 'x' || g FROM generate_series(1, 100) g",
        "INSERT INTO u SELECT g FROM generate_series(1, 10) g",
        "INSERT INTO u2 SELECT g % 7, g FROM generate_series(1, 50) g",
    ] {
        ok(&mut s, sql);
    }
    let first4 = "1|50\n2|44\n3|45\n4|46\n";
    for (sql, want) in [
        (
            "SELECT id, (SELECT (SELECT max(w) FROM u2 WHERE k = id)) FROM t WHERE id < 5 ORDER BY id",
            first4,
        ),
        (
            "SELECT id, (SELECT (SELECT v)) FROM t WHERE id < 3 ORDER BY id",
            "1|x1\n2|x2\n",
        ),
        (
            "SELECT id FROM t WHERE id = (SELECT (SELECT max(k) FROM u2 WHERE k < id)) + 1 \
             ORDER BY id",
            "1\n2\n3\n4\n5\n6\n7\n",
        ),
        (
            "SELECT id, (SELECT max(w) FROM u2 GROUP BY k HAVING k = id % 7 ORDER BY 1 LIMIT 1) \
             FROM t WHERE id < 5 ORDER BY id",
            first4,
        ),
        // nothing read from outside: still one answer
        ("SELECT (SELECT (SELECT max(id) FROM u))", "10\n"),
        (
            "SELECT pg_typeof((SELECT count(*) FROM (VALUES (1)) b(y)))",
            "bigint\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
