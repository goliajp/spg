//! 9.2.0 — an INSERT or UPDATE with a WITH clause inside a transaction
//! that writes in place: its CTEs are tables it holds while it runs, so it
//! cannot run next to readers as a plain one does. It answered "internal
//! error: the committed database was written by a statement that only
//! reads it"; PostgreSQL 18.6 runs it.

use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};
use std::net::TcpStream;

fn one(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(",")
}

fn check(s: &mut TcpStream) {
    assert_eq!(
        one(
            s,
            "SELECT string_agg(id || ':' || v, ',' ORDER BY id) FROM k"
        ),
        "1:5,2:0"
    );
    assert_eq!(
        one(s, "SELECT string_agg(v::text, ',' ORDER BY v) FROM n"),
        "3,4"
    );
}

#[test]
fn a_with_clause_runs_in_an_in_place_transaction() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    for sql in [
        "CREATE TABLE k (id int PRIMARY KEY, v int)",
        "CREATE TABLE n (v int)",
        "BEGIN",
        "INSERT INTO k VALUES (1, 0)",
        "WITH x AS (SELECT 2 i) INSERT INTO k SELECT i, 0 FROM x",
        "WITH y AS (SELECT 5 c) UPDATE k SET v = (SELECT c FROM y) WHERE id = 1",
        "WITH z AS (SELECT count(*) c FROM k) INSERT INTO n SELECT c::int + 1 FROM z",
        "COMMIT",
        "BEGIN ISOLATION LEVEL SERIALIZABLE",
        "WITH z AS (SELECT count(*) c FROM k) INSERT INTO n SELECT c::int + 2 FROM z",
        "COMMIT",
    ] {
        ok(&mut s, sql);
    }
    check(&mut s);
    child.kill().unwrap();
    let _ = child.wait();

    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    check(&mut s);
    child.kill().unwrap();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}
