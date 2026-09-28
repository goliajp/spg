//! 9.2.0 — where a sequence stands across a transaction.
//!
//! Handing a value out is never undone; putting a sequence back
//! (`TRUNCATE … RESTART IDENTITY`, `ALTER SEQUENCE … RESTART`) is part of
//! the transaction. Four things were wrong, measured against PostgreSQL
//! 18.6 with the same statements:
//!
//! * `RESTART IDENTITY` was parsed and dropped;
//! * a restart inside a transaction was lost at COMMIT;
//! * rows a serial column numbered after a transaction's first DDL were
//!   numbered again after it committed (9.1.0 too);
//! * `SAVEPOINT s; TRUNCATE t; ROLLBACK TO s` failed with "savepoint not
//!   found" and aborted the transaction.

use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};
use std::net::TcpStream;

fn one(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(",")
}

fn ids(s: &mut TcpStream, table: &str) -> String {
    one(
        s,
        &format!("SELECT string_agg(id::text, ',' ORDER BY id) FROM {table}"),
    )
}

fn server() -> (std::process::Child, TcpStream, std::path::PathBuf) {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    (child, connect(&addr), dir)
}

fn tables(s: &mut TcpStream) {
    ok(s, "CREATE TABLE a (id serial, v int)");
    ok(
        s,
        "CREATE TABLE b (id int GENERATED ALWAYS AS IDENTITY (START WITH 100 INCREMENT BY 5), v int)",
    );
    ok(s, "INSERT INTO a (v) VALUES (1), (2), (3)");
    ok(s, "INSERT INTO b (v) VALUES (1), (2)");
}

#[test]
fn restart_identity_starts_the_owned_sequences_over() {
    let (mut child, mut s, _dir) = server();
    tables(&mut s);
    ok(&mut s, "CREATE SEQUENCE free_s");
    ok(
        &mut s,
        "CREATE TABLE c (id bigint DEFAULT nextval('free_s'), v int)",
    );
    ok(&mut s, "INSERT INTO c (v) VALUES (1), (2)");
    ok(&mut s, "TRUNCATE a, b, c RESTART IDENTITY");
    ok(&mut s, "INSERT INTO a (v) VALUES (9)");
    ok(&mut s, "INSERT INTO b (v) VALUES (9)");
    ok(&mut s, "INSERT INTO c (v) VALUES (9)");
    // a sequence the table's columns do not own is not theirs to restart
    assert_eq!(
        format!(
            "{}|{}|{}",
            ids(&mut s, "a"),
            ids(&mut s, "b"),
            ids(&mut s, "c")
        ),
        "1|100|3"
    );
    ok(&mut s, "TRUNCATE a CONTINUE IDENTITY");
    ok(&mut s, "INSERT INTO a (v) VALUES (9)");
    assert_eq!(ids(&mut s, "a"), "2");
    // back to START, not to where ALTER … RESTART last put it
    ok(&mut s, "ALTER SEQUENCE a_id_seq RESTART WITH 50");
    ok(&mut s, "TRUNCATE a RESTART IDENTITY");
    ok(&mut s, "INSERT INTO a (v) VALUES (9)");
    assert_eq!(ids(&mut s, "a"), "1");
    child.kill().unwrap();
}

#[test]
fn a_restart_stands_at_commit_and_goes_at_rollback() {
    let (mut child, mut s, _dir) = server();
    tables(&mut s);
    ok(&mut s, "BEGIN");
    ok(&mut s, "TRUNCATE a RESTART IDENTITY");
    ok(&mut s, "ROLLBACK");
    ok(&mut s, "INSERT INTO a (v) VALUES (4)");
    assert_eq!(ids(&mut s, "a"), "1,2,3,4");
    ok(&mut s, "BEGIN");
    ok(&mut s, "TRUNCATE a RESTART IDENTITY");
    ok(&mut s, "INSERT INTO a (v) VALUES (1)");
    ok(&mut s, "COMMIT");
    ok(&mut s, "INSERT INTO a (v) VALUES (2)");
    assert_eq!(ids(&mut s, "a"), "1,2");
    ok(&mut s, "CREATE SEQUENCE r");
    ok(&mut s, "SELECT nextval('r'), nextval('r'), nextval('r')");
    ok(&mut s, "BEGIN");
    ok(&mut s, "ALTER SEQUENCE r RESTART WITH 1");
    ok(&mut s, "COMMIT");
    assert_eq!(one(&mut s, "SELECT nextval('r')"), "1");
    ok(&mut s, "BEGIN");
    ok(&mut s, "ALTER SEQUENCE r RESTART WITH 50");
    ok(&mut s, "ROLLBACK");
    assert_eq!(one(&mut s, "SELECT nextval('r')"), "2");
    child.kill().unwrap();
}

#[test]
fn a_savepoint_takes_back_only_what_came_after_it() {
    let (mut child, mut s, _dir) = server();
    tables(&mut s);
    ok(&mut s, "BEGIN");
    ok(&mut s, "SAVEPOINT s1");
    ok(&mut s, "TRUNCATE a RESTART IDENTITY");
    ok(&mut s, "ROLLBACK TO s1");
    ok(&mut s, "INSERT INTO a (v) VALUES (4)");
    ok(&mut s, "COMMIT");
    assert_eq!(ids(&mut s, "a"), "1,2,3,4");
    ok(&mut s, "BEGIN");
    ok(&mut s, "SAVEPOINT s1");
    ok(&mut s, "SAVEPOINT s2");
    ok(&mut s, "TRUNCATE a RESTART IDENTITY");
    ok(&mut s, "RELEASE s2");
    ok(&mut s, "ROLLBACK TO s1");
    ok(&mut s, "INSERT INTO a (v) VALUES (5)");
    ok(&mut s, "COMMIT");
    assert_eq!(ids(&mut s, "a"), "1,2,3,4,5");
    // a restart before the savepoint is kept
    ok(&mut s, "BEGIN");
    ok(&mut s, "TRUNCATE b RESTART IDENTITY");
    ok(&mut s, "SAVEPOINT s1");
    ok(&mut s, "ROLLBACK TO s1");
    ok(&mut s, "INSERT INTO b (v) VALUES (1)");
    ok(&mut s, "COMMIT");
    assert_eq!(ids(&mut s, "b"), "100");
    child.kill().unwrap();
}

#[test]
fn a_failed_statement_before_leaves_no_floor_under_the_restart() {
    let (mut child, mut s, _dir) = server();
    tables(&mut s);
    assert!(crate::e2e_table_locks_920::q(&mut s, "TRUNCATE nosuch").is_err());
    ok(&mut s, "BEGIN");
    ok(&mut s, "TRUNCATE b RESTART IDENTITY");
    ok(&mut s, "INSERT INTO b (v) VALUES (1)");
    ok(&mut s, "COMMIT");
    assert_eq!(ids(&mut s, "b"), "100");
    child.kill().unwrap();
}

#[test]
fn rows_numbered_after_a_transactions_ddl_are_not_numbered_again() {
    let (mut child, mut s, _dir) = server();
    tables(&mut s);
    ok(&mut s, "BEGIN");
    ok(&mut s, "ALTER TABLE a ADD COLUMN z int");
    ok(&mut s, "INSERT INTO a (v) VALUES (4)");
    ok(&mut s, "COMMIT");
    ok(&mut s, "INSERT INTO a (v) VALUES (5)");
    assert_eq!(ids(&mut s, "a"), "1,2,3,4,5");
    child.kill().unwrap();
}

#[test]
fn a_savepoint_outlives_the_transactions_first_ddl() {
    let (mut child, mut s, _dir) = server();
    tables(&mut s);
    ok(&mut s, "CREATE TABLE other (x int)");
    ok(&mut s, "BEGIN");
    ok(&mut s, "SAVEPOINT s1");
    ok(&mut s, "INSERT INTO a (v) VALUES (4)");
    ok(&mut s, "TRUNCATE other");
    ok(&mut s, "ROLLBACK TO s1");
    assert_eq!(ids(&mut s, "a"), "1,2,3");
    ok(&mut s, "SAVEPOINT s2");
    ok(&mut s, "ALTER TABLE other ADD COLUMN y int");
    ok(&mut s, "RELEASE s2");
    ok(&mut s, "COMMIT");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(attname, ',' ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'other'::regclass AND attnum > 0"
        ),
        "x,y"
    );
    child.kill().unwrap();
}

#[test]
fn a_restart_comes_back_after_a_crash() {
    let (mut child, mut s, dir) = server();
    tables(&mut s);
    ok(&mut s, "BEGIN");
    ok(&mut s, "TRUNCATE a RESTART IDENTITY");
    ok(&mut s, "INSERT INTO a (v) VALUES (1)");
    ok(&mut s, "COMMIT");
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    ok(&mut s, "INSERT INTO a (v) VALUES (2)");
    assert_eq!(ids(&mut s, "a"), "1,2");
    child.kill().unwrap();
}

#[test]
fn a_transaction_on_a_copy_numbers_after_what_others_took() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut a = connect(&addr);
    let mut b = connect(&addr);
    tables(&mut a);
    ok(&mut a, "BEGIN");
    ok(&mut a, "CREATE TABLE elsewhere (x int)");
    ok(&mut b, "INSERT INTO a (v) VALUES (4)");
    ok(&mut a, "INSERT INTO a (v) VALUES (5)");
    ok(&mut a, "COMMIT");
    assert_eq!(one(&mut a, "SELECT id FROM a WHERE v = 5"), "5");
    child.kill().unwrap();
}
