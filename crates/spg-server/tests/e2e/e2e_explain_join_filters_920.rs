//! 9.2.0 — EXPLAIN shows each WHERE condition of a join on the scan of
//! the FROM item it reads, as PostgreSQL 18.6 pushes it down. SPG hung
//! the whole WHERE on the first table's scan with its qualifiers dropped
//! (`Filter: ((a = 2) AND (a = 1))` for `x.a = 2 AND y.a = 1`), put a
//! condition on a subquery under another table, and printed `Join
//! Filter: (TRUE)` for `ON true`.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_join_condition_filters_the_scan_it_reads() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE tt (a int, b int)",
        "INSERT INTO tt VALUES (1, 10), (2, 20)",
        "CREATE TABLE uu (a int)",
        "INSERT INTO uu VALUES (1)",
        "ANALYZE tt",
        "ANALYZE uu",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "EXPLAIN (COSTS OFF) SELECT x.a FROM tt x JOIN uu y ON true WHERE x.a = 2 AND y.a = 1",
            "Nested Loop\n  ->  Seq Scan on tt x\n        Filter: (a = 2)\n  ->  Seq Scan on uu y\n        Filter: (a = 1)\n",
        ),
        (
            "EXPLAIN (COSTS OFF) SELECT x.a FROM uu y JOIN (SELECT * FROM tt) x ON true WHERE x.a = 2",
            "Nested Loop\n  ->  Seq Scan on uu y\n  ->  Seq Scan on tt\n        Filter: (a = 2)\n",
        ),
        (
            "EXPLAIN (COSTS OFF) SELECT x.a FROM (SELECT * FROM tt) x JOIN uu y ON true WHERE x.a = 2",
            "Nested Loop\n  ->  Seq Scan on tt\n        Filter: (a = 2)\n  ->  Seq Scan on uu y\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
