//! 9.2.0 — a transaction that ran DDL keeps the rows others committed to
//! the tables it only wrote rows to.
//!
//! After its first DDL a transaction works on a copy of the database, and
//! its COMMIT installed every table it had written as the copy held it:
//! a row another session committed to one of them in the meantime was
//! gone. Measured against PostgreSQL 18.6 with the same interleavings,
//! which keeps every row; 9.1.0 lost them the same way.

use crate::e2e_table_locks_920::{connect, ok, q, spawn, unique_dir};
use std::net::TcpStream;

fn one(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(",")
}

fn values(s: &mut TcpStream) -> String {
    one(s, "SELECT string_agg(v::text, ',' ORDER BY v) FROM t")
}

fn two_sessions() -> (
    std::process::Child,
    TcpStream,
    TcpStream,
    std::path::PathBuf,
) {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let mut a = connect(&addr);
    let b = connect(&addr);
    ok(
        &mut a,
        "CREATE TABLE t (id serial PRIMARY KEY, v int UNIQUE)",
    );
    ok(&mut a, "INSERT INTO t (v) VALUES (1), (2), (3)");
    (child, a, b, dir)
}

#[test]
fn a_row_committed_between_the_ddl_and_the_write_stays() {
    let (mut child, mut a, mut b, _dir) = two_sessions();
    ok(&mut a, "BEGIN");
    ok(&mut a, "CREATE TABLE elsewhere (x int)");
    ok(&mut b, "INSERT INTO t (v) VALUES (4)");
    ok(&mut b, "UPDATE t SET v = 20 WHERE v = 2");
    ok(&mut b, "DELETE FROM t WHERE v = 3");
    ok(&mut a, "INSERT INTO t (v) VALUES (5)");
    ok(&mut a, "COMMIT");
    assert_eq!(values(&mut a), "1,4,5,20");
    // and the numbering went on past both
    assert_eq!(one(&mut a, "SELECT count(DISTINCT id) FROM t"), "4");
    child.kill().unwrap();
}

#[test]
fn a_row_committed_after_the_write_stays() {
    let (mut child, mut a, mut b, _dir) = two_sessions();
    ok(&mut a, "BEGIN");
    ok(&mut a, "CREATE TABLE elsewhere (x int)");
    ok(&mut a, "INSERT INTO t (v) VALUES (5)");
    ok(&mut a, "DELETE FROM t WHERE v = 1");
    ok(&mut b, "INSERT INTO t (v) VALUES (4)");
    ok(&mut a, "COMMIT");
    assert_eq!(values(&mut a), "2,3,4,5");
    child.kill().unwrap();
}

#[test]
fn rows_written_before_the_ddl_are_not_written_twice() {
    let (mut child, mut a, mut b, _dir) = two_sessions();
    ok(&mut a, "BEGIN");
    ok(&mut a, "INSERT INTO t (v) VALUES (5)");
    ok(&mut a, "UPDATE t SET v = 10 WHERE v = 1");
    ok(&mut a, "CREATE TABLE elsewhere (x int)");
    ok(&mut a, "INSERT INTO t (v) VALUES (6)");
    ok(&mut b, "INSERT INTO t (v) VALUES (4)");
    ok(&mut a, "COMMIT");
    assert_eq!(values(&mut a), "2,3,4,5,6,10");
    child.kill().unwrap();
}

#[test]
fn a_key_taken_meanwhile_is_refused_where_it_is_inserted() {
    let (mut child, mut a, mut b, _dir) = two_sessions();
    ok(&mut a, "BEGIN");
    ok(&mut a, "CREATE TABLE elsewhere (x int)");
    ok(&mut b, "INSERT INTO t (v) VALUES (7)");
    let err = q(&mut a, "INSERT INTO t (v) VALUES (7)").unwrap_err();
    assert!(err.starts_with("23505"), "{err}");
    ok(&mut a, "ROLLBACK");
    assert_eq!(values(&mut a), "1,2,3,7");
    child.kill().unwrap();
}

#[test]
fn each_statement_sees_what_others_committed() {
    let (mut child, mut a, mut b, _dir) = two_sessions();
    ok(&mut a, "BEGIN");
    ok(&mut a, "CREATE TABLE elsewhere (x int)");
    ok(&mut a, "INSERT INTO t (v) VALUES (5)");
    ok(&mut b, "INSERT INTO t (v) VALUES (4)");
    ok(&mut b, "CREATE TABLE u (y int)");
    ok(&mut b, "INSERT INTO u VALUES (1)");
    assert_eq!(values(&mut a), "1,2,3,4,5");
    assert_eq!(one(&mut a, "SELECT count(*) FROM u"), "1");
    ok(&mut a, "COMMIT");
    assert_eq!(values(&mut a), "1,2,3,4,5");
    child.kill().unwrap();
}

#[test]
fn the_merged_table_comes_back_the_same_after_a_crash() {
    let (mut child, mut a, mut b, dir) = two_sessions();
    ok(&mut a, "BEGIN");
    ok(&mut a, "CREATE TABLE elsewhere (x int)");
    ok(&mut b, "INSERT INTO t (v) VALUES (4)");
    ok(&mut a, "INSERT INTO t (v) VALUES (5)");
    ok(&mut a, "COMMIT");
    let before = one(
        &mut a,
        "SELECT string_agg(id || ':' || v, ',' ORDER BY v) FROM t",
    );
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(id || ':' || v, ',' ORDER BY v) FROM t"
        ),
        before
    );
    assert_eq!(values(&mut s), "1,2,3,4,5");
    child.kill().unwrap();
}

/// A table the transaction wrote rows to and then locked exclusively takes
/// the committed rows when it locks it, and is its own from there.
#[test]
fn ddl_after_the_rows_works_on_the_committed_rows_too() {
    for (ddl, check, expected) in [
        ("TRUNCATE t", "SELECT count(*) FROM t", "0"),
        (
            "CREATE INDEX t_w ON t (v)",
            "SELECT string_agg(v::text, ',' ORDER BY v) || '/' || \
             (SELECT count(*) FROM pg_indexes WHERE indexname = 't_w') FROM t",
            "1,2,3,4,5/1",
        ),
        (
            "ALTER TABLE t ADD COLUMN w int DEFAULT 9",
            "SELECT string_agg(v || ':' || w, ',' ORDER BY v) FROM t",
            "1:9,2:9,3:9,4:9,5:9",
        ),
    ] {
        let (mut child, mut a, mut b, _dir) = two_sessions();
        ok(&mut a, "BEGIN");
        ok(&mut a, "CREATE TABLE elsewhere (x int)");
        ok(&mut a, "INSERT INTO t (v) VALUES (5)");
        ok(&mut b, "INSERT INTO t (v) VALUES (4)");
        ok(&mut a, ddl);
        ok(&mut a, "COMMIT");
        assert_eq!(one(&mut a, check), expected, "{ddl}");
        child.kill().unwrap();
    }
}

#[test]
fn an_index_made_after_the_first_ddl_is_kept() {
    let (mut child, mut a, _b, _dir) = two_sessions();
    ok(&mut a, "BEGIN");
    ok(&mut a, "CREATE TABLE elsewhere (x int)");
    ok(&mut a, "CREATE INDEX t_w ON t (v)");
    ok(&mut a, "COMMIT");
    assert_eq!(
        one(
            &mut a,
            "SELECT count(*) FROM pg_class WHERE relname = 't_w'"
        ),
        "1"
    );
    child.kill().unwrap();
}

#[test]
fn a_second_ddl_on_the_table_keeps_the_first() {
    let (mut child, mut a, mut b, _dir) = two_sessions();
    ok(&mut a, "BEGIN");
    ok(&mut a, "CREATE TABLE elsewhere (x int)");
    ok(&mut a, "INSERT INTO t (v) VALUES (5)");
    ok(&mut b, "INSERT INTO t (v) VALUES (4)");
    ok(&mut a, "CREATE INDEX t_w ON t (v)");
    ok(&mut a, "ALTER TABLE t ADD COLUMN w int DEFAULT 9");
    ok(&mut a, "COMMIT");
    assert_eq!(
        one(
            &mut a,
            "SELECT string_agg(v || ':' || w, ',' ORDER BY v) || '/' || \
             (SELECT count(*) FROM pg_indexes WHERE indexname = 't_w') FROM t"
        ),
        "1:9,2:9,3:9,4:9,5:9/1"
    );
    child.kill().unwrap();
}

#[test]
fn rows_written_in_place_before_the_ddl_are_kept() {
    let (mut child, mut a, mut b, _dir) = two_sessions();
    ok(&mut a, "BEGIN");
    ok(&mut a, "INSERT INTO t (v) VALUES (5)");
    ok(&mut a, "DELETE FROM t WHERE v = 1");
    ok(&mut a, "CREATE TABLE elsewhere (x int)");
    ok(&mut b, "INSERT INTO t (v) VALUES (4)");
    ok(&mut a, "COMMIT");
    assert_eq!(values(&mut a), "2,3,4,5");
    child.kill().unwrap();
}

#[test]
fn a_table_another_transaction_dropped_is_gone() {
    let (mut child, mut a, mut b, _dir) = two_sessions();
    ok(&mut a, "CREATE TABLE gone (z int)");
    ok(&mut a, "BEGIN");
    ok(&mut a, "CREATE TABLE elsewhere (x int)");
    ok(&mut b, "DROP TABLE gone");
    assert!(
        q(&mut a, "SELECT * FROM gone")
            .unwrap_err()
            .starts_with("42P01")
    );
    child.kill().unwrap();
}

#[test]
fn a_relation_another_transaction_made_has_one_oid_in_every_view() {
    let (mut child, mut a, mut b, _dir) = two_sessions();
    ok(&mut a, "BEGIN");
    ok(&mut a, "CREATE TABLE mine (x int)");
    ok(&mut b, "CREATE TABLE theirs1 (x int)");
    ok(&mut a, "SELECT 1");
    ok(&mut b, "CREATE TABLE theirs2 (x int)");
    let sql = "SELECT string_agg(relname || '=' || oid, ',' ORDER BY relname) \
               FROM pg_class WHERE relname IN ('theirs1', 'theirs2')";
    assert_eq!(one(&mut a, sql), one(&mut b, sql));
    assert_eq!(
        one(
            &mut a,
            "SELECT count(DISTINCT oid) FROM pg_class WHERE relname IN ('mine', 'theirs1', 'theirs2')"
        ),
        "3"
    );
    ok(&mut a, "COMMIT");
    assert_eq!(one(&mut a, sql), one(&mut b, sql));
    child.kill().unwrap();
}
