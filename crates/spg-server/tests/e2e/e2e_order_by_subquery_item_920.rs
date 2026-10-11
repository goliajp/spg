//! 9.2.0 — ordering by a select-list subquery, by position or by name.
//! `SELECT (SELECT max(vals) FROM lk) FROM lj ORDER BY 1` said `ORDER BY
//! position 20 is not in select list`: the subquery's value took the
//! key's place and then read as a position. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_subquery_item_orders_by_position_and_name() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE lj (id int, val int)",
        "CREATE TABLE lk (id int, vals int)",
        "INSERT INTO lj VALUES (1, 2), (2, 3)",
        "INSERT INTO lk VALUES (1, 10), (2, 20)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT (SELECT max(vals) FROM lk) FROM lj ORDER BY 1",
            "20,20",
        ),
        ("SELECT (SELECT 20) FROM lj ORDER BY 1", "20,20"),
        (
            "SELECT id, (SELECT max(vals) FROM lk) FROM lj ORDER BY 2, 1 DESC",
            "2|20,1|20",
        ),
        (
            "SELECT (SELECT max(vals) FROM lk) AS m FROM lj ORDER BY m",
            "20,20",
        ),
        ("SELECT id FROM lj ORDER BY 1 DESC", "2,1"),
        // over UNION a position stays a position until the rows combine
        (
            "SELECT id FROM lj UNION ALL SELECT id FROM lk ORDER BY 1 DESC",
            "2,2,1,1",
        ),
        (
            "SELECT id, (SELECT max(vals) FROM lk) FROM lj UNION ALL SELECT id, vals FROM lk \
             ORDER BY 2 DESC, 1",
            "1|20,2|20,2|20,1|10",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
