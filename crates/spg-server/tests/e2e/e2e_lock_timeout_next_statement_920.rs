//! 9.2.0 — after an autocommit statement gives up waiting for a row lock,
//! the connection's next statement matches the rows it names, not the
//! ones the failed statement had matched. The commit queue's lock timeout
//! left the failed statement's notes behind, so the next UPDATE that had
//! to wait kept only those rows and answered `UPDATE 0`, changing nothing
//! and refusing nothing, where PostgreSQL 18.6 (and 9.1.0) time it out.

use crate::e2e_table_locks_920::{connect, ok, q, spawn, unique_dir};

#[test]
fn the_statement_after_a_lock_timeout_matches_its_own_rows() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _g = crate::common::ChildGuard(child);
    let (mut a, mut b) = (connect(&addr), connect(&addr));
    ok(&mut a, "CREATE TABLE u1 (id int PRIMARY KEY, v int)");
    ok(&mut a, "INSERT INTO u1 VALUES (1, 0), (2, 0)");
    ok(&mut b, "SET lock_timeout = '300ms'");
    ok(&mut a, "BEGIN");
    ok(&mut a, "UPDATE u1 SET v = 1 WHERE id IN (1, 2)");
    for id in [2, 1] {
        let waited = q(&mut b, &format!("UPDATE u1 SET v = 2 WHERE id = {id}"));
        assert!(
            waited.as_ref().is_err_and(|e| e.contains("lock timeout")),
            "id {id}: {waited:?}"
        );
    }
    ok(&mut a, "ROLLBACK");
    ok(&mut b, "UPDATE u1 SET v = 3 WHERE id = 1");
    assert_eq!(
        ok(
            &mut b,
            "SELECT string_agg(id || ':' || v, ',' ORDER BY id) FROM u1"
        )
        .join(""),
        "1:3,2:0"
    );
}
