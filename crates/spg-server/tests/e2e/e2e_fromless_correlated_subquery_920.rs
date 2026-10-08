//! 9.2.0 — a correlated subquery with no FROM reads the outer row. Every
//! column it names is an outer one, qualified or not, and so is every
//! column a subquery nested in it names; `(SELECT a)`, `(SELECT abs(a))`
//! and `(SELECT (SELECT a + b))` raised `column "a" does not exist` or a
//! resolver error. A derived table's column list names its columns for
//! the same question, and `ORDER BY` an alias of an integer constant
//! orders by that column rather than reading the constant as a position.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_subquery_with_no_from_reads_the_outer_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE r2 (a int, b int)");
    ok(&mut s, "INSERT INTO r2 VALUES (1, 1), (1, 2), (2, 3)");
    ok(
        &mut s,
        "CREATE FUNCTION f60(x int) RETURNS bigint LANGUAGE sql \
         AS 'SELECT count(*) FROM r2 WHERE a = x'",
    );
    for (sql, want) in [
        ("SELECT b, (SELECT a) FROM r2 ORDER BY b", "1|1,2|1,3|2"),
        ("SELECT b, (SELECT a + 1) FROM r2 ORDER BY b", "1|2,2|2,3|3"),
        (
            "SELECT b, (SELECT a::text) FROM r2 ORDER BY b",
            "1|1,2|1,3|2",
        ),
        (
            "SELECT b, (SELECT CASE WHEN a > 1 THEN 'y' END) FROM r2 ORDER BY b",
            "1|NULL,2|NULL,3|y",
        ),
        (
            "SELECT b FROM r2 WHERE (SELECT f60(a)) > 1 ORDER BY b",
            "1,2",
        ),
        (
            "SELECT b, (SELECT f60(a)) FROM r2 ORDER BY b",
            "1|2,2|2,3|1",
        ),
        (
            "SELECT b, (SELECT (SELECT a + b)) FROM r2 ORDER BY b",
            "1|2,2|3,3|5",
        ),
        (
            "SELECT b, (SELECT (SELECT r2.a + 1)) FROM r2 ORDER BY b",
            "1|2,2|2,3|3",
        ),
        (
            "SELECT b FROM r2 WHERE EXISTS (SELECT a WHERE a > 1) ORDER BY b",
            "3",
        ),
        (
            "SELECT b, ARRAY(SELECT a) FROM r2 ORDER BY b",
            "1|{1},2|{1},3|{2}",
        ),
        (
            "SELECT b, (SELECT a AS z ORDER BY z) FROM r2 ORDER BY b",
            "1|1,2|1,3|2",
        ),
        (
            "SELECT b, (SELECT a FROM (SELECT 5) s(q)) FROM r2 ORDER BY b",
            "1|1,2|1,3|2",
        ),
        ("SELECT 5 AS z, b FROM r2 ORDER BY z, b", "5|1,5|2,5|3"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let _ = child.kill();
    let _ = child.wait();
}
