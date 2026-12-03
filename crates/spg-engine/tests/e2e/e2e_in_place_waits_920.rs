//! 9.2.0 — a transaction that writes the committed tables in place, as the
//! server runs one: a statement that writes and then has to wait runs again
//! whole, and what it wrote before it moved to a copy of the database is its
//! own at COMMIT. Outcomes are PostgreSQL 18.6's.

use spg_engine::{Engine, EngineError, QueryResult, TxId};

const AUTO: TxId = TxId(0);
const A: TxId = TxId(41);
const B: TxId = TxId(42);

fn run(e: &mut Engine, sql: &str, tx: TxId) {
    e.execute_in(sql, tx)
        .unwrap_or_else(|err| panic!("{sql}: {err}"));
}

fn one(e: &mut Engine, sql: &str) -> String {
    let QueryResult::Rows { rows, .. } = e.execute_in(sql, AUTO).expect(sql) else {
        panic!("{sql}");
    };
    (rows.iter())
        .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn a_statement_that_waits_after_writing_starts_over() {
    for sql in [
        "WITH w AS (UPDATE o SET v = v + 1 RETURNING 1) UPDATE n SET v = v + 1",
        "UPDATE ip SET v = v + 1",
    ] {
        let mut root = Engine::new();
        root.detach_world();
        let mut e = root.enter_write();
        for sql in [
            "CREATE TABLE o (v int)",
            "CREATE TABLE n (v int)",
            "CREATE TABLE ip (v int)",
            "CREATE TABLE ic () INHERITS (ip)",
            "INSERT INTO o VALUES (0)",
            "INSERT INTO n VALUES (0)",
            "INSERT INTO ip VALUES (0)",
            "INSERT INTO ic VALUES (0)",
        ] {
            run(&mut e, sql, AUTO);
        }
        run(&mut e, "BEGIN", B);
        run(&mut e, "UPDATE n SET v = v", B);
        run(&mut e, "UPDATE ic SET v = v", B);
        run(&mut e, "BEGIN", A);
        e.begin_row_redo(A);
        let waits = e.execute_in(sql, A);
        assert!(
            matches!(waits, Err(EngineError::LockWouldBlock)),
            "{sql}: {waits:?}"
        );
        run(&mut e, "COMMIT", B);
        run(&mut e, sql, A);
        run(&mut e, "COMMIT", A);
        let total = "SELECT sum(v) FROM (TABLE o UNION ALL TABLE n UNION ALL TABLE ip) q";
        assert_eq!(one(&mut e, total), "2", "{sql}");
    }
}

#[test]
fn a_frozen_snapshot_keeps_its_savepoint_marks_and_unfired_keys() {
    for (setup, writes, left) in [
        (
            "SELECT 1",
            [
                "SAVEPOINT s",
                "UPDATE pa SET x = 1 WHERE id = 1",
                "DELETE FROM pa WHERE id = 3",
            ],
            "1 2",
        ),
        (
            "ALTER TABLE ch DISABLE TRIGGER ALL; ALTER TABLE pa DISABLE TRIGGER ALL",
            ["SELECT 1", "UPDATE pa SET id = 33 WHERE id = 3", "SELECT 1"],
            "1 2 3",
        ),
    ] {
        let mut root = Engine::new();
        root.detach_world();
        let mut e = root.enter_write();
        for sql in [
            "CREATE TABLE pa (id int PRIMARY KEY, x int)",
            "CREATE TABLE ch (id int, pid int REFERENCES pa ON DELETE CASCADE ON UPDATE CASCADE)",
            "CREATE TABLE other (a int)",
            "INSERT INTO pa VALUES (1, 0), (2, 0), (3, 0)",
            "INSERT INTO ch VALUES (10, 1), (20, 2), (30, 3)",
        ] {
            run(&mut e, sql, AUTO);
        }
        for sql in setup.split("; ") {
            run(&mut e, sql, AUTO);
        }
        run(&mut e, "BEGIN ISOLATION LEVEL REPEATABLE READ", A);
        e.begin_row_redo(A);
        for sql in writes {
            run(&mut e, sql, A);
        }
        run(&mut e, "INSERT INTO other VALUES (1)", AUTO);
        run(&mut e, "COMMIT", A);
        assert_eq!(
            one(&mut e, "SELECT pid FROM ch ORDER BY 1"),
            left,
            "{writes:?}"
        );
    }
}

#[test]
fn a_savepoints_marks_outlive_ddl_and_another_commit() {
    for level in ["READ COMMITTED", "REPEATABLE READ"] {
        let mut root = Engine::new();
        root.detach_world();
        let mut e = root.enter_write();
        run(&mut e, "CREATE TABLE t (id int, x int)", AUTO);
        run(&mut e, "INSERT INTO t VALUES (1, 0), (2, 0), (3, 0)", AUTO);
        run(&mut e, &format!("BEGIN ISOLATION LEVEL {level}"), A);
        e.begin_row_redo(A);
        for sql in [
            "INSERT INTO t VALUES (5, 0)",
            "SAVEPOINT s",
            "UPDATE t SET x = 1 WHERE id = 1",
            "DELETE FROM t WHERE id = 3",
            "CREATE TABLE made (a int)",
            // on its copy of the database, the table written again
            "UPDATE t SET x = 2 WHERE id = 2",
        ] {
            run(&mut e, sql, A);
        }
        run(&mut e, "INSERT INTO t VALUES (4, 0)", AUTO);
        run(&mut e, "COMMIT", A);
        let rows = "SELECT id || ':' || x FROM t ORDER BY 1";
        assert_eq!(one(&mut e, rows), "1:1 2:2 4:0 5:0", "{level}");
    }
}

#[test]
fn a_cascade_keeps_an_expression_index_current() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE pa (id int PRIMARY KEY)",
        "CREATE TABLE ch (id int, pid int REFERENCES pa ON UPDATE CASCADE)",
        "CREATE UNIQUE INDEX ce ON ch ((pid + 1))",
        "INSERT INTO pa SELECT * FROM generate_series(1, 500)",
        "INSERT INTO ch SELECT i, i FROM generate_series(1, 500) i",
        "UPDATE pa SET id = 1000 WHERE id = 3",
    ] {
        run(&mut e, sql, AUTO);
    }
    let found = "SELECT id FROM ch WHERE pid + 1 = 1001";
    assert_eq!(one(&mut e, found), "3");
    run(&mut e, "INSERT INTO pa VALUES (3)", AUTO);
    run(&mut e, "INSERT INTO ch VALUES (501, 3)", AUTO);
    assert!(e.execute("INSERT INTO ch VALUES (502, 1000)").is_err());
}
