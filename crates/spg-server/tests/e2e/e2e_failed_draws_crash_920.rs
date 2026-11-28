//! 9.2.0 — a sequence value a failed statement drew is not handed out
//! again after a crash, and the rows committed after it keep their
//! numbers. The log holds the statements that succeeded and recovery runs
//! them again, so it numbered every row after a failed insert one lower
//! than it had been numbered (a committed `id` 3 came back as 2) and gave
//! the next insert a value already handed out. The answers are
//! PostgreSQL 18.6's, and on the MySQL wire MySQL 9.7.4's.

use std::time::Duration;

use crate::common;
use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_scalar};
use crate::e2e_routine_commit_920::native;
use crate::e2e_table_locks_920::unique_dir;

const RUN: &[(&str, &str)] = &[
    ("CREATE TABLE s (id serial PRIMARY KEY, v int UNIQUE)", ""),
    ("INSERT INTO s (v) VALUES (1)", ""),
    (
        "INSERT INTO s (v) VALUES (1)",
        "ERROR:  23505: duplicate key value violates unique constraint \"s_v_key\"",
    ),
    ("INSERT INTO s (v) VALUES (2) RETURNING id", "3"),
    ("BEGIN", ""),
    ("INSERT INTO s (v) VALUES (3)", ""),
    (
        "INSERT INTO s (v) VALUES (3)",
        "ERROR:  23505: duplicate key value violates unique constraint \"s_v_key\"",
    ),
    ("ROLLBACK", ""),
    ("BEGIN", ""),
    ("SAVEPOINT a", ""),
    (
        "INSERT INTO s (v) VALUES (1)",
        "ERROR:  23505: duplicate key value violates unique constraint \"s_v_key\"",
    ),
    ("ROLLBACK TO a", ""),
    ("INSERT INTO s (v) VALUES (4) RETURNING id", "7"),
    ("COMMIT", ""),
    ("CREATE SEQUENCE sq", ""),
    (
        "SELECT nextval('sq') / 0",
        "ERROR:  22012: division by zero",
    ),
];

const KEPT: &[(&str, &str)] = &[
    (
        "SELECT string_agg(id || ':' || v, ',' ORDER BY v) FROM s",
        "1:1,3:2,7:4",
    ),
    ("SELECT last_value FROM s_id_seq", "7"),
    ("SELECT last_value, is_called FROM sq", "1|t"),
];

#[test]
fn a_value_a_failed_statement_drew_is_not_handed_out_again_after_a_crash() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    check(&mut s, RUN);
    let mut child = across_restarts(&dir, child, |s| check(s, KEPT));
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_mysql_auto_increment_value_is_not_handed_out_again_after_a_crash() {
    let dir = unique_dir();
    let spawn = || {
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .with_pgwire()
            .with_mysqlwire()
            .spawn();
        (common::ChildGuard(raw), addrs.mysqlwire.expect("mysql"))
    };
    let (mut guard, addr) = spawn();
    let mut my = auth_open_mode_with_db(&addr, "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    exec_ok(
        &mut my,
        "CREATE TABLE t (id int AUTO_INCREMENT PRIMARY KEY, v int UNIQUE)",
    );
    exec_ok(&mut my, "INSERT INTO t (v) VALUES (1)");
    assert_eq!(err_of(&mut my, "INSERT INTO t (v) VALUES (2), (1)").0, 1062);
    exec_ok(&mut my, "INSERT INTO t (v) VALUES (3)");
    let _ = guard.0.kill();
    let _ = guard.0.wait();
    let (_guard, addr) = spawn();
    let mut my = auth_open_mode_with_db(&addr, "app");
    exec_ok(&mut my, "INSERT INTO t (v) VALUES (4)");
    assert_eq!(
        query_scalar(&mut my, "SELECT GROUP_CONCAT(id ORDER BY id) FROM t"),
        "1,4,5"
    );
}

#[test]
fn a_native_statement_that_failed_hands_its_values_out_once() {
    let dir = unique_dir();
    let spawn = || {
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("spg.db"))
            .arg("-")
            .arg_path(&dir.join("wal.log"))
            .with_pgwire()
            .spawn();
        (common::ChildGuard(raw), addrs)
    };
    let (mut guard, addrs) = spawn();
    let mut n = common::connect_to(&addrs.native);
    n.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    native(
        &mut n,
        "CREATE TABLE s (id serial PRIMARY KEY, v int UNIQUE)",
    )
    .unwrap();
    native(&mut n, "INSERT INTO s (v) VALUES (1)").unwrap();
    assert!(native(&mut n, "INSERT INTO s (v) VALUES (1)").is_err());
    native(&mut n, "BEGIN").unwrap();
    assert!(native(&mut n, "INSERT INTO s (v) VALUES (1)").is_err());
    native(&mut n, "ROLLBACK").unwrap();
    native(&mut n, "INSERT INTO s (v) VALUES (2)").unwrap();
    let _ = guard.0.kill();
    let _ = guard.0.wait();
    let (_guard, addrs) = spawn();
    let mut s = crate::e2e_table_locks_920::connect(&addrs.pgwire.expect("pgwire"));
    assert_eq!(
        crate::e2e_table_locks_920::ok(
            &mut s,
            "SELECT string_agg(id || ':' || v, ',' ORDER BY v) FROM s"
        )
        .join(""),
        "1:1,4:2"
    );
}
