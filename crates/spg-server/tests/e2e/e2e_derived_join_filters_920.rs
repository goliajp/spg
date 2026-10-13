//! 9.2.0 — a WHERE condition on a subquery, VALUES list, unnest or
//! generate_series that a join reads is applied. A condition naming only
//! such a relation was handed to its scan, which ignored it, and the join
//! no longer tested it either: `SELECT x.a FROM (SELECT * FROM tt) x JOIN
//! uu y ON true WHERE x.a = 2` returned both rows of tt. Expected values
//! are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_condition_on_a_derived_relation_in_a_join_is_applied() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE tt (a int, b int)",
        "INSERT INTO tt VALUES (1, 10), (2, 20)",
        "CREATE TABLE uu (a int)",
        "INSERT INTO uu VALUES (1)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT x.a FROM (SELECT * FROM tt) x JOIN uu y ON true WHERE x.a = 2",
            "2\n",
        ),
        (
            "SELECT x.a FROM uu y JOIN (SELECT * FROM tt) x ON true WHERE x.a = 2",
            "2\n",
        ),
        (
            "SELECT x.a FROM (SELECT * FROM tt) x JOIN uu y ON true WHERE x.b = 20",
            "2\n",
        ),
        (
            "SELECT x.a FROM (SELECT * FROM tt) x JOIN uu y ON true WHERE x.a + 0 = 2",
            "2\n",
        ),
        (
            "SELECT x.a FROM (SELECT * FROM tt) x JOIN uu y ON true WHERE y.a = 1 AND x.a = 2",
            "2\n",
        ),
        (
            "SELECT x.a FROM (SELECT * FROM tt) AS x CROSS JOIN uu WHERE x.a = 2",
            "2\n",
        ),
        (
            "SELECT x.a FROM (SELECT * FROM tt) x JOIN uu y ON true WHERE 2 = x.a",
            "2\n",
        ),
        (
            "SELECT x.a FROM (SELECT * FROM tt) x JOIN uu y ON true WHERE x.a IN (2)",
            "2\n",
        ),
        (
            "SELECT x.a FROM (SELECT * FROM tt WHERE b > 0) x JOIN uu y ON true WHERE x.a = 2",
            "2\n",
        ),
        (
            "SELECT count(*) FROM (SELECT * FROM tt) x JOIN uu y ON true WHERE x.a = 2",
            "1\n",
        ),
        (
            "SELECT u.x FROM unnest(ARRAY[1,2]) u(x) JOIN uu y ON true WHERE u.x = 2",
            "2\n",
        ),
        (
            "SELECT u.x FROM uu y JOIN unnest(ARRAY[1,2]) u(x) ON true WHERE u.x = 2",
            "2\n",
        ),
        (
            "SELECT g FROM generate_series(1,3) g JOIN uu y ON true WHERE g = 3",
            "3\n",
        ),
        (
            "SELECT g FROM uu y JOIN generate_series(1,3) g ON true WHERE g = 3",
            "3\n",
        ),
        (
            "SELECT x.a, y.a FROM (SELECT * FROM tt) x LEFT JOIN uu y ON x.a = y.a WHERE x.a = 2",
            "2|\n",
        ),
        (
            "SELECT x.a FROM (VALUES (1),(2)) x(a) JOIN uu y ON true WHERE x.a = 2",
            "2\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
