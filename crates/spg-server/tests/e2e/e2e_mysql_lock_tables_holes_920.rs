//! 9.2.0 — what a session holding `LOCK TABLES` may do, and waits beside it.
//!
//! Measured on MySQL 9.7.4: DDL on a table the session did not lock is 1100
//! (`ALTER TABLE`, `TRUNCATE`, `CREATE INDEX`, `RENAME TABLE`), and on one it
//! locked `READ` 1099, as is `SELECT … FOR UPDATE`; a view must be locked
//! itself, and locking it lets the session use its tables too; `LOW_PRIORITY
//! WRITE` is a syntax error. SPG let the DDL through, and skipped views. A
//! statement waiting for a held lock stops at `KILL QUERY` (1317), and a
//! cycle of waits through a held lock is a deadlock, not two waits that last
//! until `lock_wait_timeout`.

use crate::e2e_mysql_lock_tables_blocks_writer_920::{
    answer, connect, in_background, ok, run, spawn, still_waiting, unique_dir,
};
use std::time::{Duration, Instant};

#[test]
fn ddl_on_a_table_not_locked_is_1100_and_on_one_locked_read_1099() {
    let dir = unique_dir("ddl");
    let (_g, addr) = spawn(&dir);
    let mut a = connect(&addr);
    ok(&mut a, "CREATE TABLE t (a INT)");
    ok(&mut a, "CREATE TABLE u (a INT)");
    assert_eq!(run(&mut a, "LOCK TABLES t LOW_PRIORITY WRITE"), Err(1064));
    assert_eq!(
        run(&mut a, "LOCK TABLES t AS x LOW_PRIORITY WRITE"),
        Err(1064)
    );
    ok(&mut a, "LOCK TABLES t WRITE");
    for sql in [
        "ALTER TABLE u ADD COLUMN b INT",
        "TRUNCATE u",
        "CREATE INDEX iu ON u (a)",
        "RENAME TABLE u TO u2",
        "ALTER TABLE u RENAME TO u2",
    ] {
        assert_eq!(run(&mut a, sql), Err(1100), "{sql}");
    }
    ok(&mut a, "ALTER TABLE t ADD COLUMN b INT");
    ok(&mut a, "CREATE INDEX it ON t (a)");
    ok(&mut a, "TRUNCATE t");
    ok(&mut a, "INSERT INTO t VALUES (1, 1)");
    ok(&mut a, "LOCK TABLES t READ");
    for sql in [
        "ALTER TABLE t ADD COLUMN c INT",
        "TRUNCATE t",
        "CREATE INDEX it2 ON t (a)",
        "RENAME TABLE t TO t3",
        "SELECT * FROM t FOR UPDATE",
        "DROP TABLE t",
    ] {
        assert_eq!(run(&mut a, sql), Err(1099), "{sql}");
    }
    assert_eq!(ok(&mut a, "SELECT a FROM t FOR SHARE"), ["1"]);
    ok(&mut a, "UNLOCK TABLES");
    ok(&mut a, "ALTER TABLE u ADD COLUMN b INT");
}

#[test]
fn a_view_is_locked_as_itself_and_as_its_tables() {
    let dir = unique_dir("view");
    let (_g, addr) = spawn(&dir);
    let mut a = connect(&addr);
    ok(&mut a, "CREATE TABLE t (a INT)");
    ok(&mut a, "CREATE TABLE u (a INT)");
    ok(&mut a, "INSERT INTO t VALUES (1)");
    ok(&mut a, "CREATE VIEW vt AS SELECT a FROM t");
    ok(&mut a, "LOCK TABLES t WRITE");
    assert_eq!(run(&mut a, "SELECT * FROM vt"), Err(1100));
    ok(&mut a, "LOCK TABLES vt READ");
    assert_eq!(ok(&mut a, "SELECT a FROM vt"), ["1"]);
    assert_eq!(ok(&mut a, "SELECT a FROM t"), ["1"]);
    assert_eq!(run(&mut a, "SELECT * FROM u"), Err(1100));
    let b = in_background(connect(&addr), "INSERT INTO t VALUES (2)");
    still_waiting(&b, "B's INSERT into the table of A's READ-locked view");
    ok(&mut a, "UNLOCK TABLES");
    assert_eq!(answer(&b).0, Ok(Vec::new()));
}

#[test]
fn kill_query_stops_a_statement_waiting_for_a_held_lock() {
    let dir = unique_dir("kill");
    let (_g, addr) = spawn(&dir);
    let mut a = connect(&addr);
    ok(&mut a, "CREATE TABLE t (a INT)");
    ok(&mut a, "LOCK TABLES t WRITE");
    let mut b = connect(&addr);
    let id = ok(&mut b, "SELECT CONNECTION_ID()").remove(0);
    let w = in_background(b, "INSERT INTO t VALUES (1)");
    still_waiting(&w, "B's INSERT");
    let mut c = connect(&addr);
    ok(&mut c, &format!("KILL QUERY {id}"));
    let (r, waited) = answer(&w);
    assert_eq!(r, Err(1317), "after {waited:?}");
    ok(&mut a, "UNLOCK TABLES");
    assert_eq!(ok(&mut c, "SELECT count(*) FROM t"), ["0"]);
}

/// A holds `t` READ and waits to lock a row B locked; B waits to write `t`.
/// One of them must be told 1213 at once: before, the cycle ran through the
/// version of A's LOCK TABLES, which never waits, and both waited out
/// `lock_wait_timeout`. (MySQL 9.7.4 makes B's `FOR UPDATE` wait for A's
/// READ lock instead, so there no cycle forms; either way nobody hangs.)
#[test]
fn a_cycle_of_waits_through_a_held_lock_does_not_hang() {
    let dir = unique_dir("cycle");
    let (_g, addr) = spawn(&dir);
    let mut a = connect(&addr);
    ok(&mut a, "CREATE TABLE t (a INT PRIMARY KEY, b INT)");
    ok(&mut a, "INSERT INTO t VALUES (1, 1)");
    ok(&mut a, "SET lock_wait_timeout = 30");
    ok(&mut a, "SET innodb_lock_wait_timeout = 30");
    ok(&mut a, "LOCK TABLES t READ");
    let mut b = connect(&addr);
    ok(&mut b, "SET lock_wait_timeout = 30");
    ok(&mut b, "SET innodb_lock_wait_timeout = 30");
    ok(&mut b, "BEGIN");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let t0 = Instant::now();
        let locked = run(&mut b, "SELECT a FROM t WHERE a = 1 FOR UPDATE");
        let wrote = run(&mut b, "UPDATE t SET b = 5 WHERE a = 1");
        let _ = run(&mut b, "COMMIT");
        tx.send((locked, wrote, t0.elapsed())).unwrap();
    });
    std::thread::sleep(Duration::from_millis(800));
    let t0 = Instant::now();
    let shared = run(&mut a, "SELECT a FROM t WHERE a = 1 FOR SHARE");
    let a_waited = t0.elapsed();
    ok(&mut a, "UNLOCK TABLES");
    let (locked, wrote, b_took) = rx
        .recv_timeout(Duration::from_secs(15))
        .expect("B finishes once A has unlocked");
    let answers = [&shared, &locked, &wrote];
    assert!(a_waited < Duration::from_secs(10), "A waited {a_waited:?}");
    assert!(b_took < Duration::from_secs(12), "B took {b_took:?}");
    assert!(!answers.iter().any(|r| **r == Err(1205)), "{answers:?}");
    assert!(
        answers.iter().all(|r| r.is_ok() || **r == Err(1213)),
        "{answers:?}"
    );
}
