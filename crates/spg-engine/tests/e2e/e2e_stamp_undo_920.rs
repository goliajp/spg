//! 9.2.0 (N1) — an autocommit write that fails after writing leaves
//! nothing, taken back by the version it stamped its rows with rather than
//! by a copy of the database from before it.
//!
//! RETURNING is evaluated after the rows are written, so a failing
//! RETURNING list is a statement that fails with its writes already made.
//! PostgreSQL 18: `INSERT … RETURNING 1/0` inserts nothing; the UPDATE and
//! DELETE forms change nothing.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).expect(sql) {
        QueryResult::Rows { rows, .. } => format!("{rows:?}"),
        other => panic!("{sql}: {other:?}"),
    }
}

fn fresh() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY, v text)",
        "CREATE INDEX p_v ON p (v)",
        "INSERT INTO p VALUES (1, 'one'), (2, 'two')",
    ] {
        e.execute(sql).expect(sql);
    }
    e
}

#[test]
fn a_write_whose_returning_fails_leaves_nothing() {
    let mut e = fresh();
    let before = rows(&mut e, "SELECT * FROM p ORDER BY id");
    for sql in [
        "INSERT INTO p VALUES (3, 'three'), (4, 'four') RETURNING 1 / (id - id)",
        "UPDATE p SET v = v || '!' RETURNING 1 / (id - id)",
        "UPDATE p SET id = id + 10 RETURNING 1 / (id - id)",
        "DELETE FROM p WHERE id = 1 RETURNING 1 / (id - id)",
    ] {
        assert!(e.execute(sql).is_err(), "{sql} must fail");
        assert_eq!(
            rows(&mut e, "SELECT * FROM p ORDER BY id"),
            before,
            "after {sql}"
        );
        assert_eq!(
            rows(&mut e, "SELECT id FROM p WHERE v = 'one'"),
            rows(&mut fresh(), "SELECT id FROM p WHERE v = 'one'"),
            "through the index, after {sql}"
        );
    }
    // The keys the failed statements wrote are free again.
    e.execute("INSERT INTO p VALUES (3, 'three')").unwrap();
    e.execute("UPDATE p SET id = 11 WHERE id = 1").unwrap();
    assert_eq!(
        rows(&mut e, "SELECT id FROM p ORDER BY id"),
        "[Row { values: [Int(2)] }, Row { values: [Int(3)] }, Row { values: [Int(11)] }]"
    );
}
