//! 9.2.0 — a composite B-tree is walked for ORDER BY only over columns
//! its keys order as the column does.
//!
//! A composite key is a tuple of raw cells, which orders text by bytes.
//! On a column that compares by a locale, `CREATE INDEX kn2_m ON kn2 (a, b)`
//! made `SELECT a FROM kn2 ORDER BY a LIMIT 3` answer `A,a,A` in byte order
//! where PostgreSQL 18.6 answers `a,a,A`. Expected values are PostgreSQL
//! 18.6's for the same statements.

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};
use std::net::TcpStream;

fn rows(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(",")
}

fn check_all(s: &mut TcpStream, cases: &[(&str, &str)]) {
    ok(s, "SET enable_seqscan = off");
    for (sql, want) in cases {
        assert_eq!(rows(s, sql), *want, "{sql}");
    }
}

#[test]
fn a_composite_index_on_a_locale_column_does_not_give_its_order() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    for sql in [
        "CREATE TABLE kn2 (a text COLLATE \"en_US\", b text COLLATE \"en_US\", \
         c text COLLATE \"C\")",
        "INSERT INTO kn2 VALUES ('b','y','b'), ('A','x','A'), ('a','Y','a'), ('B','X','B'), \
         ('a','x','a'), ('A','X','A')",
        "CREATE INDEX kn2_m ON kn2 (a, b)",
        "CREATE INDEX kn2_cm ON kn2 (c, b)",
        "CREATE TABLE kp (a text COLLATE \"en_US\", n int, PRIMARY KEY (a, n))",
        "INSERT INTO kp VALUES ('B',1), ('a',1), ('c',1), ('A',2)",
        // NOT NULL, so a multi-term ORDER BY may walk the tree
        "CREATE TABLE kq (c text COLLATE \"C\" NOT NULL, b text COLLATE \"en_US\" NOT NULL)",
        "INSERT INTO kq SELECT c, b FROM kn2",
        "CREATE INDEX kq_cb ON kq (c, b)",
    ] {
        ok(&mut s, sql);
    }
    check_all(
        &mut s,
        &[
            ("SELECT a FROM kn2 ORDER BY a LIMIT 3", "a,a,A"),
            ("SELECT a FROM kn2 ORDER BY a DESC LIMIT 3", "B,b,A"),
            ("SELECT a FROM kn2 ORDER BY a", "a,a,A,A,b,B"),
            (
                "SELECT a, b FROM kn2 ORDER BY a, b",
                "a|x,a|Y,A|x,A|X,b|y,B|X",
            ),
            (
                "SELECT a, b FROM kn2 ORDER BY a DESC, b DESC",
                "B|X,b|y,A|X,A|x,a|Y,a|x",
            ),
            (
                "SELECT a, b FROM kn2 ORDER BY a, b LIMIT 4",
                "a|x,a|Y,A|x,A|X",
            ),
            (
                "SELECT a FROM kn2 WHERE a COLLATE \"C\" < 'b' ORDER BY 1",
                "a,a,A,A,B",
            ),
            (
                "SELECT a FROM kn2 WHERE a < 'c' ORDER BY a LIMIT 4",
                "a,a,A,A",
            ),
            (
                "SELECT a FROM kn2 ORDER BY a COLLATE \"C\" LIMIT 3",
                "A,A,B",
            ),
            // a byte-ordered leading column still walks; the locale column after it does not
            ("SELECT c FROM kn2 ORDER BY c LIMIT 3", "A,A,B"),
            (
                "SELECT c, b FROM kn2 ORDER BY c, b",
                "A|x,A|X,B|X,a|x,a|Y,b|y",
            ),
            (
                "SELECT c, b FROM kn2 ORDER BY c DESC, b DESC LIMIT 4",
                "b|y,a|Y,a|x,B|X",
            ),
            ("SELECT b FROM kn2 WHERE c = 'a' ORDER BY b", "x,Y"),
            ("SELECT b FROM kn2 WHERE a = 'A' ORDER BY b", "x,X"),
            (
                "SELECT c, b FROM kq ORDER BY c, b",
                "A|x,A|X,B|X,a|x,a|Y,b|y",
            ),
            (
                "SELECT c, b FROM kq ORDER BY c DESC, b DESC LIMIT 4",
                "b|y,a|Y,a|x,B|X",
            ),
            ("SELECT a FROM kp ORDER BY a LIMIT 3", "a,A,B"),
            ("SELECT a, n FROM kp ORDER BY a, n", "a|1,A|2,B|1,c|1"),
        ],
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_composite_index_in_a_locale_database_does_not_give_its_order() {
    let dir = unique_dir();
    let (mut child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .env("SPG_LC_COLLATE", "en_US.utf8")
        .spawn();
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    for sql in [
        "CREATE TABLE m (a text, b int, PRIMARY KEY (a, b))",
        "INSERT INTO m VALUES ('B',1), ('a',1), ('c',1), ('b',2)",
        "CREATE TABLE m2 (a text, b text)",
        "INSERT INTO m2 VALUES ('b','y'), ('A','x'), ('a','Y'), ('B','X')",
        "CREATE INDEX m2_ab ON m2 (a, b)",
        "CREATE INDEX m2_ba ON m2 (b, a)",
    ] {
        ok(&mut s, sql);
    }
    check_all(
        &mut s,
        &[
            ("SELECT a FROM m ORDER BY a LIMIT 3", "a,b,B"),
            ("SELECT a FROM m ORDER BY a DESC LIMIT 2", "c,B"),
            ("SELECT a, b FROM m ORDER BY a, b", "a|1,b|2,B|1,c|1"),
            ("SELECT a FROM m2 ORDER BY a LIMIT 3", "a,A,b"),
            ("SELECT a, b FROM m2 ORDER BY a, b", "a|Y,A|x,b|y,B|X"),
            ("SELECT b FROM m2 ORDER BY b COLLATE \"C\" LIMIT 3", "X,Y,x"),
        ],
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
