//! The first row written to a datadir whose database has no name yet names
//! it, also when a transaction writes it. The transaction's statement ran
//! next to other connections' reads and stopped with `internal error … the
//! committed database was written by a statement that only reads it`. A
//! datadir written by 9.1.0 has no name, nor does one filled over the
//! `postgres` maintenance database.

use crate::e2e_database_names_920::login;
use crate::e2e_drop_column_920::start;
use crate::e2e_pg_extended::{send_bind_text, send_execute, send_parse, send_sync};
use crate::e2e_table_locks_920::{ok, read_reply, unique_dir};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::Child;

fn extended(s: &mut TcpStream, sql: &str) {
    send_parse(s, "", sql);
    send_bind_text(s, "", "", &[]);
    send_execute(s, "");
    send_sync(s);
    read_reply(s).unwrap_or_else(|(e, _)| panic!("{sql}: {e}"));
}

/// A server on a new datadir whose database has a table and no name.
fn unnamed() -> (PathBuf, Child, String, TcpStream) {
    let dir = unique_dir();
    let (child, _) = start(&dir);
    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    let mut admin = login(&addr, Some("postgres")).unwrap();
    ok(&mut admin, "CREATE TABLE t (a int PRIMARY KEY, b int)");
    ok(&mut admin, "INSERT INTO t VALUES (1, 0), (2, 0)");
    (dir, child, addr, admin)
}

/// `write` is the first write of a session on `app`, in a transaction.
fn first_write(prepare: Option<&str>, write: &str, wire: fn(&mut TcpStream, &str)) {
    let (_, mut child, addr, mut admin) = unnamed();
    let mut s = login(&addr, Some("app")).unwrap();
    if let Some(sql) = prepare {
        ok(&mut s, sql);
    }
    ok(&mut s, "BEGIN");
    wire(&mut s, write);
    let inside = ok(&mut s, "SELECT a, b FROM t ORDER BY a");
    ok(&mut s, "COMMIT");
    assert_ne!(inside, ["1|0", "2|0"], "{write}");
    assert_eq!(ok(&mut admin, "SELECT a, b FROM t ORDER BY a"), inside);
    assert_eq!(
        login(&addr, Some("other")).map(|_| ()),
        Err("3D000 database \"other\" does not exist".into()),
        "{write}: the database is named app"
    );
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn a_transaction_may_write_the_first_row_of_an_unnamed_database() {
    let simple: fn(&mut TcpStream, &str) = |s, sql| {
        ok(s, sql);
    };
    for write in [
        "INSERT INTO t VALUES (3, 3)",
        "UPDATE t SET b = 7 WHERE a = 1",
        "DELETE FROM t WHERE a = 2",
    ] {
        first_write(None, write, simple);
        first_write(None, write, extended);
    }
    let p = "PREPARE p AS INSERT INTO t VALUES (3, 3)";
    first_write(Some(p), "EXECUTE p", simple);
}

#[test]
fn a_write_rolled_back_names_nothing() {
    let (_, mut child, addr, mut admin) = unnamed();
    let mut other = login(&addr, Some("other")).unwrap();
    ok(&mut other, "BEGIN");
    ok(&mut other, "INSERT INTO t VALUES (3, 3)");
    // nor is the name another connection's to see before the COMMIT
    ok(&mut login(&addr, Some("app")).unwrap(), "SELECT 1");
    ok(&mut other, "ROLLBACK");
    ok(&mut other, "BEGIN");
    ok(&mut other, "SAVEPOINT s");
    ok(&mut other, "UPDATE t SET b = 3");
    ok(&mut other, "ROLLBACK TO s");
    ok(&mut other, "COMMIT");
    let mut app = login(&addr, Some("app")).unwrap();
    ok(&mut app, "INSERT INTO t VALUES (4, 4)");
    assert!(login(&addr, Some("other")).is_err());
    let rows = ok(&mut admin, "SELECT a, b FROM t ORDER BY a");
    assert_eq!(rows, ["1|0", "2|0", "4|4"]);
    let _ = child.kill();
    let _ = child.wait();
}

/// The name is kept when another connection is reading meanwhile, and so
/// are the rows other connections commit before the transaction does.
#[test]
fn a_first_write_next_to_other_connections() {
    for in_transaction in [false, true] {
        let (dir, mut child, addr, mut admin) = unnamed();
        let mut reader = login(&addr, Some("postgres")).unwrap();
        let read = std::thread::spawn(move || {
            ok(
                &mut reader,
                "SELECT count(*) FROM t WHERE pg_sleep(1) IS NOT NULL",
            )
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        let mut app = login(&addr, Some("app")).unwrap();
        if in_transaction {
            ok(&mut app, "BEGIN");
        }
        ok(&mut app, "INSERT INTO t VALUES (3, 3)");
        if in_transaction {
            ok(&mut admin, "INSERT INTO t VALUES (4, 4)");
            ok(&mut admin, "UPDATE t SET b = 1 WHERE a = 1");
            ok(&mut app, "UPDATE t SET b = 2 WHERE a = 2");
            ok(&mut app, "COMMIT");
        }
        read.join().unwrap();
        assert!(login(&addr, Some("other")).is_err(), "named app");
        let rows = ok(&mut admin, "SELECT a, b FROM t ORDER BY a");
        let expected: &[&str] = if in_transaction {
            &["1|1", "2|2", "3|3", "4|4"]
        } else {
            &["1|0", "2|0", "3|3"]
        };
        assert_eq!(rows, expected);
        // after a crash too
        child.kill().unwrap();
        child.wait().unwrap();
        let (mut child, _) = start(&dir);
        let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
        assert!(login(&addr, Some("other")).is_err(), "still named app");
        let mut app = login(&addr, Some("app")).unwrap();
        assert_eq!(ok(&mut app, "SELECT a, b FROM t ORDER BY a"), expected);
        let _ = child.kill();
        let _ = child.wait();
    }
}
