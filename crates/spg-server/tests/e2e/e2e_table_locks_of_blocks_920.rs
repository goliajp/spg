//! 9.2.0 — tables two sessions made at once are locked apart.
//!
//! Locks are held on a table's number. A transaction block counted in its
//! own copy of the catalog, so a table it made and one another session made
//! meanwhile had the same number: a lock on either held up the other, and so
//! did a lock on a row. On PostgreSQL 18.6 neither waits.

use std::sync::mpsc;
use std::time::Duration;

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, q, spawn, unique_dir};

/// What B's `sql` says while A's block is open; a B that waits for A
/// never answers.
fn answers(mut b: std::net::TcpStream, sql: &'static str) -> Result<Vec<String>, String> {
    let (said, hears) = mpsc::channel();
    std::thread::spawn(move || {
        let r = q(&mut b, sql);
        let _ = said.send(r);
    });
    let r = hears.recv_timeout(Duration::from_secs(20));
    r.unwrap_or_else(|_| panic!("{sql}: waits for a lock on another table"))
}

/// A and B at a server where A made `ta` in a block begun by `begin` and B
/// made `tb` beside it, one row in each; A is in a second such block.
fn two_tables(begin: &str) -> (common::ChildGuard, [std::net::TcpStream; 2]) {
    let (child, addr) = spawn(&unique_dir());
    let guard = common::ChildGuard(child);
    let (mut a, mut b) = (connect(&addr), connect(&addr));
    ok(&mut a, begin);
    ok(&mut a, "CREATE TABLE ta (i int PRIMARY KEY)");
    ok(&mut b, "CREATE TABLE tb (i int PRIMARY KEY)");
    ok(&mut a, "INSERT INTO ta VALUES (1)");
    ok(&mut a, "COMMIT");
    ok(&mut b, "INSERT INTO tb VALUES (1)");
    ok(&mut a, begin);
    (guard, [a, b])
}

const LEVELS: [&str; 2] = ["BEGIN", "BEGIN ISOLATION LEVEL REPEATABLE READ"];

#[test]
fn a_row_lock_holds_up_no_table_made_meanwhile() {
    for begin in LEVELS {
        let (_server, [mut a, b]) = two_tables(begin);
        ok(&mut a, "UPDATE ta SET i = 1 WHERE i = 1");
        let said = answers(b, "UPDATE tb SET i = 1 WHERE i = 1 RETURNING i");
        assert_eq!(said, Ok(vec!["1".to_string()]), "{begin}");
        ok(&mut a, "COMMIT");
    }
}

#[test]
fn a_table_lock_holds_up_no_table_made_meanwhile() {
    for begin in LEVELS {
        let (_server, [mut a, b]) = two_tables(begin);
        ok(&mut a, "LOCK TABLE ta IN ACCESS EXCLUSIVE MODE");
        let said = answers(b, "SELECT count(*) FROM tb");
        assert_eq!(said, Ok(vec!["1".to_string()]), "{begin}");
        ok(&mut a, "COMMIT");
    }
}
