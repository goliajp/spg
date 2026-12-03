//! 9.2.0 — what a statement runs apart reads as the statement does. A WITH
//! query, a view's body and a SECURITY DEFINER function counted the rows
//! another transaction had not committed, and such a function kept advisory
//! locks, `pg_sleep` and the statement's timeout to itself. Expected values
//! are PostgreSQL 18.6's.

use crate::common::ChildGuard;
use crate::e2e_drop_column_920::{err, one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const STEPS: &[&str] = &[
    "CREATE ROLE o1",
    "CREATE ROLE rd LOGIN",
    "CREATE TABLE t (a int)",
    "INSERT INTO t VALUES (1), (2)",
    "GRANT ALL ON t TO o1, rd",
    "CREATE FUNCTION dc() RETURNS bigint LANGUAGE sql SECURITY DEFINER AS 'SELECT count(*) FROM t'",
    "ALTER FUNCTION dc() OWNER TO o1",
    "CREATE FUNCTION ds() RETURNS SETOF int LANGUAGE sql SECURITY DEFINER AS 'SELECT a FROM t'",
    "ALTER FUNCTION ds() OWNER TO o1",
    "CREATE FUNCTION ic() RETURNS bigint LANGUAGE sql AS 'SELECT count(*) FROM t'",
    "CREATE VIEW vf AS SELECT ic() AS n",
    "GRANT SELECT ON vf TO rd",
];

const CTE: &str = "WITH w AS MATERIALIZED (SELECT count(*) c FROM t) SELECT w.c FROM w, w x";
const CALLS: &str = "SELECT dc(), (SELECT count(*) FROM ds())";

#[test]
fn a_part_of_a_statement_sees_no_open_transactions_rows() {
    let dir = unique_dir();
    let (child, mut a) = start(&dir);
    let _guard = ChildGuard(child);
    for sql in STEPS {
        ok(&mut a, sql);
    }
    let mut b = reconnect(&dir);
    // the writer's own rows are seen, and nobody else's, before and after
    for end in ["ROLLBACK", "COMMIT"] {
        ok(&mut a, "BEGIN");
        ok(&mut a, "INSERT INTO t VALUES (3)");
        ok(&mut a, "SAVEPOINT s");
        ok(&mut a, "INSERT INTO t VALUES (4)");
        assert_eq!(one(&mut a, CTE), "4");
        assert_eq!(one(&mut a, CALLS), "4|4");
        assert_eq!(one(&mut b, CTE), "2");
        assert_eq!(one(&mut b, CALLS), "2|2");
        ok(&mut b, "SET ROLE rd");
        assert_eq!(one(&mut b, "SELECT n FROM vf"), "2");
        ok(&mut b, "RESET ROLE");
        ok(&mut a, end);
    }
    assert_eq!(one(&mut b, CTE), "4");
    // one view of the database for the whole transaction
    ok(&mut b, "BEGIN ISOLATION LEVEL REPEATABLE READ");
    assert_eq!(one(&mut b, CTE), "4");
    ok(&mut a, "INSERT INTO t VALUES (5)");
    assert_eq!(one(&mut b, CTE), "4");
    assert_eq!(one(&mut b, CALLS), "4|4");
    ok(&mut b, "COMMIT");
    assert_eq!(one(&mut b, CALLS), "5|5");
}

#[test]
fn a_definer_function_shares_its_sessions_locks_and_time() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = ChildGuard(child);
    for sql in STEPS {
        ok(&mut s, sql);
    }
    for (name, returns, body) in [
        ("d_lock(int)", "bool", "SELECT pg_try_advisory_lock($1)"),
        ("d_free(int)", "bool", "SELECT pg_advisory_unlock($1)"),
        ("d_nap()", "void", "SELECT pg_sleep(30)"),
        (
            "d_ps()",
            "bigint",
            "SELECT count(*) FROM pg_prepared_statements",
        ),
    ] {
        let how = "LANGUAGE sql SECURITY DEFINER";
        ok(
            &mut s,
            &format!("CREATE FUNCTION {name} RETURNS {returns} {how} AS '{body}'"),
        );
        ok(&mut s, &format!("ALTER FUNCTION {name} OWNER TO o1"));
    }
    ok(
        &mut s,
        "CREATE FUNCTION il(int) RETURNS bool LANGUAGE sql AS 'SELECT pg_try_advisory_lock($1)'",
    );
    ok(&mut s, "CREATE VIEW vk AS SELECT il(78) AS l");
    ok(&mut s, "GRANT SELECT ON vk TO rd");
    let mut b = reconnect(&dir);
    assert_eq!(one(&mut s, "SELECT d_lock(991)"), "t");
    assert_eq!(
        one(&mut b, "SELECT d_lock(991), pg_try_advisory_lock(991)"),
        "f|f"
    );
    assert_eq!(one(&mut s, "SELECT pg_advisory_unlock(991)"), "t");
    assert_eq!(one(&mut s, "SELECT pg_try_advisory_lock(5)"), "t");
    assert_eq!(one(&mut s, "SELECT d_free(5)"), "t");
    assert_eq!(one(&mut b, "SELECT pg_try_advisory_lock(5)"), "t");
    ok(&mut s, "SET ROLE rd");
    assert_eq!(one(&mut s, "SELECT l FROM vk"), "t");
    assert_eq!(one(&mut s, "SELECT pg_advisory_unlock(78)"), "t");
    ok(&mut s, "RESET ROLE");
    ok(&mut s, "PREPARE p AS SELECT 1");
    assert_eq!(one(&mut s, "SELECT d_ps()"), "1");
    ok(&mut s, "SET statement_timeout = '300ms'");
    assert_eq!(
        err(&mut s, "SELECT d_nap()"),
        "57014 canceling statement due to statement timeout"
    );
}

#[test]
fn a_part_of_a_statement_keeps_and_awaits_table_locks() {
    let dir = unique_dir();
    let (child, mut a) = start(&dir);
    let _guard = ChildGuard(child);
    for sql in STEPS {
        ok(&mut a, sql);
    }
    ok(&mut a, "CREATE TABLE u (x int)");
    let mut b = reconnect(&dir);
    let held = "SELECT count(*) FROM pg_locks WHERE mode = 'AccessExclusiveLock' \
                AND relation = 'u'::regclass";
    // what a transaction holds outlives its reads
    for read in ["SELECT n FROM vf", "SELECT dc()", CTE, CALLS] {
        ok(&mut a, "BEGIN");
        ok(&mut a, "ALTER TABLE u ADD COLUMN k int DEFAULT 9");
        ok(&mut a, "SET LOCAL ROLE rd");
        ok(&mut a, read);
        ok(&mut a, "RESET ROLE");
        assert_eq!(one(&mut a, held), "1", "{read}");
        ok(&mut b, "SET lock_timeout = '200ms'");
        assert!(err(&mut b, "INSERT INTO u(x) VALUES (8)").starts_with("55P03"));
        ok(&mut b, "RESET lock_timeout");
        ok(&mut a, "ROLLBACK");
    }
    // a read waits for the DDL, and leaves no request behind
    for read in ["SELECT n FROM vf", "SELECT dc()", CTE] {
        ok(&mut a, "BEGIN");
        ok(&mut a, "ALTER TABLE t ADD COLUMN z int");
        let reader = std::thread::spawn(move || {
            let n = one(&mut b, read);
            (b, n)
        });
        std::thread::sleep(std::time::Duration::from_millis(400));
        assert!(!reader.is_finished(), "{read}");
        ok(&mut a, "ROLLBACK");
        let (conn, n) = reader.join().unwrap();
        b = conn;
        assert_eq!(n, "2", "{read}");
        ok(&mut a, "SET lock_timeout = '5s'");
        ok(&mut a, "ALTER TABLE t ALTER COLUMN a SET NOT NULL");
        ok(&mut a, "ALTER TABLE t ALTER COLUMN a DROP NOT NULL");
    }
}
