//! 9.2.0 — EXECUTE of a statement that writes runs in the transaction it
//! is in: it ran outside it, so a ROLLBACK, or a ROLLBACK TO an earlier
//! savepoint, left what it wrote. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_rollback_takes_back_what_execute_wrote() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE ct (a int)",
        "INSERT INTO ct VALUES (1), (2)",
        "PREPARE i AS INSERT INTO ct VALUES ($1)",
        "PREPARE u AS UPDATE ct SET a = a + 100",
        "PREPARE d AS DELETE FROM ct RETURNING a",
    ] {
        ok(&mut s, sql);
    }
    let rows = "SELECT string_agg(a::text, ',' ORDER BY a) FROM ct";
    let mut other = reconnect(&dir);
    for begin in ["BEGIN", "BEGIN ISOLATION LEVEL REPEATABLE READ"] {
        for first in [
            "SELECT 1",
            "INSERT INTO ct VALUES (50)",
            "CREATE TABLE made (a int)",
        ] {
            for execute in ["EXECUTE i(7)", "EXECUTE u", "EXECUTE d"] {
                ok(&mut s, begin);
                ok(&mut s, first);
                ok(&mut s, execute);
                // no other session sees it
                assert_eq!(one(&mut other, rows), "1,2", "{first}; {execute}");
                ok(&mut s, "ROLLBACK");
                assert_eq!(one(&mut s, rows), "1,2", "{first}; {execute}");
            }
        }
    }
    ok(&mut s, "BEGIN");
    ok(&mut s, "EXECUTE i(3)");
    ok(&mut s, "SAVEPOINT s");
    ok(&mut s, "EXECUTE i(4)");
    assert_eq!(one(&mut s, rows), "1,2,3,4");
    ok(&mut s, "ROLLBACK TO s");
    ok(&mut s, "COMMIT");
    ok(&mut s, "EXECUTE i(5)");
    let child = across_restarts(&dir, child, |s| assert_eq!(one(s, rows), "1,2,3,5"));
    let _guard = crate::common::ChildGuard(child);
}
