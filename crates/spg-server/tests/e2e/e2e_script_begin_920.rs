//! 9.2.0 — a `BEGIN` inside a transaction, as PostgreSQL 18.6 takes it.
//!
//! In a multi-statement simple query, `BEGIN` turns the implicit block
//! into the client's own transaction, which stays open after the message:
//! SPG committed it at the end of the message, so a ROLLBACK that followed
//! took nothing back. And a second `BEGIN` in an open transaction, which
//! PostgreSQL only warns about, started the transaction's row logging over:
//! a table the transaction had created vanished from it, and a write to a
//! table without a key failed (`row redo: table "b" has no replica
//! identity`).

use crate::common;
use crate::e2e_pg_extended::{cells, read_until_ready, send_query, unique_tmpdir};

struct Answer {
    status: u8,
    rows: Vec<Vec<Option<Vec<u8>>>>,
    errors: Vec<String>,
    warned: bool,
}

fn q(s: &mut std::net::TcpStream, sql: &str) -> Answer {
    send_query(s, sql);
    let mut a = Answer {
        status: 0,
        rows: Vec::new(),
        errors: Vec::new(),
        warned: false,
    };
    for m in read_until_ready(s) {
        match m.ty {
            b'D' => a.rows.push(cells(&m.body)),
            b'E' => a.errors.push(String::from_utf8_lossy(&m.body).into_owned()),
            b'N' => a.warned |= String::from_utf8_lossy(&m.body).contains("C25001"),
            b'Z' => a.status = m.body[0],
            _ => {}
        }
    }
    a
}

fn count(s: &mut std::net::TcpStream, table: &str) -> String {
    let a = q(s, &format!("SELECT count(*) FROM {table}"));
    assert!(a.errors.is_empty(), "{:?}", a.errors);
    String::from_utf8(a.rows[0][0].clone().unwrap()).unwrap()
}

/// A server that logs, so its transactions are logged as their rows.
fn logging_server() -> (common::ChildGuard, std::net::TcpStream) {
    let dir = unique_tmpdir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .arg("-")
        .arg_path(&dir.join("spg.wal"))
        .with_pgwire()
        .spawn();
    let s = crate::e2e_pg_extended::open(addrs.pgwire.as_ref().unwrap());
    (common::ChildGuard(child), s)
}

#[test]
fn a_begin_in_a_script_leaves_the_transaction_open() {
    let (_guard, mut s) = logging_server();
    q(&mut s, "CREATE TABLE b (x int)");

    let a = q(
        &mut s,
        "BEGIN; CREATE TABLE a (x int); INSERT INTO a VALUES (1)",
    );
    assert_eq!((a.status, a.errors.len()), (b'T', 0));
    q(&mut s, "ROLLBACK");
    assert!(q(&mut s, "SELECT count(*) FROM a").errors[0].contains("C42P01"));

    // what ran before the BEGIN is in the same block
    let a = q(
        &mut s,
        "INSERT INTO b VALUES (1); BEGIN; INSERT INTO b VALUES (2)",
    );
    assert_eq!((a.status, a.errors.len()), (b'T', 0), "{:?}", a.errors);
    q(&mut s, "ROLLBACK");
    assert_eq!(count(&mut s, "b"), "0");

    // a failure leaves the client's transaction aborted, not rolled back
    let a = q(&mut s, "BEGIN; INSERT INTO b VALUES (3); SELECT 1/0");
    assert_eq!(a.status, b'E');
    q(&mut s, "ROLLBACK");

    // a BEGIN that fails leaves the block the server's, rolled back
    let a = q(
        &mut s,
        "SELECT 1; BEGIN ISOLATION LEVEL SERIALIZABLE; SELECT 1",
    );
    assert_eq!((a.status, a.errors.len()), (b'I', 1));

    // the second BEGIN is in the client's block, and warns
    let a = q(&mut s, "BEGIN; BEGIN");
    assert_eq!((a.status, a.warned), (b'T', true));
    q(&mut s, "ROLLBACK");

    let a = q(
        &mut s,
        "INSERT INTO b VALUES (6); BEGIN; COMMIT; INSERT INTO b VALUES (7)",
    );
    assert_eq!((a.status, a.errors.len()), (b'I', 0), "{:?}", a.errors);
    assert_eq!(count(&mut s, "b"), "2");
}

#[test]
fn a_second_begin_keeps_what_the_transaction_did() {
    let (_guard, mut s) = logging_server();
    q(&mut s, "CREATE TABLE b (x int)");
    for sql in [
        "BEGIN",
        "CREATE TABLE x (a int)",
        "INSERT INTO x VALUES (1)",
    ] {
        assert!(q(&mut s, sql).errors.is_empty(), "{sql}");
    }
    assert!(q(&mut s, "BEGIN").warned);
    assert_eq!(count(&mut s, "x"), "1");
    q(&mut s, "COMMIT");
    assert_eq!(count(&mut s, "x"), "1");

    for sql in [
        "BEGIN",
        "INSERT INTO b VALUES (1)",
        "BEGIN",
        "INSERT INTO b VALUES (2)",
    ] {
        let a = q(&mut s, sql);
        assert!(a.errors.is_empty(), "{sql}: {:?}", a.errors);
    }
    assert_eq!(q(&mut s, "COMMIT").status, b'I');
    assert_eq!(count(&mut s, "b"), "2");
}
