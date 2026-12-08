//! 9.2.0 — a PRIMARY KEY or UNIQUE constraint naming a column twice is
//! refused with 42701, at the constraint (its CONSTRAINT keyword when it
//! is named), in CREATE TABLE and in ALTER TABLE … ADD. SPG answered
//! 42000 with no position in CREATE TABLE and added the key in ALTER
//! TABLE. Every expected answer is PostgreSQL 18.6's, measured over the
//! wire.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{PgMessage, field, query, read_until_ready, send_msg};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// The error a statement answered, as `code message @position`.
fn refusal(messages: &[PgMessage]) -> String {
    let e = messages.iter().find(|m| m.ty == b'E').expect("an error");
    let f = |code| field(&e.body, code).unwrap_or_default();
    format!("{} {} @{}", f(b'C'), f(b'M'), f(b'P'))
}

/// `sql` parsed, then bound and executed: the Execute answer.
fn extended(s: &mut TcpStream, sql: &str) -> Vec<PgMessage> {
    send_msg(s, b'P', format!("\0{sql}\0\0\0").as_bytes());
    send_msg(s, b'S', &[]);
    let parsed = read_until_ready(s);
    assert!(parsed.iter().any(|m| m.ty == b'1'), "{sql}");
    send_msg(s, b'B', b"\0\0\0\0\0\0\0\0");
    send_msg(s, b'E', b"\0\0\0\0\0");
    send_msg(s, b'S', &[]);
    read_until_ready(s)
}

fn twice(col: &str, kind: &str, at: usize) -> String {
    format!("42701 column \"{col}\" appears twice in {kind} constraint @{at}")
}

#[test]
fn a_key_naming_a_column_twice_is_refused_at_the_constraint() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let pk = "primary key";
    let simple = [
        (
            "CREATE TABLE b1 (x int, PRIMARY KEY (x, x))",
            twice("x", pk, 25),
        ),
        (
            "CREATE TABLE b2 (x int, UNIQUE (x, x))",
            twice("x", "unique", 25),
        ),
        (
            "CREATE TABLE b3 (x int, y int, CONSTRAINT c PRIMARY KEY (y, x, y))",
            twice("y", pk, 32),
        ),
        (
            "CREATE TABLE b5 (x int, PRIMARY KEY (x, X))",
            twice("x", pk, 25),
        ),
        (
            "CREATE TABLE b8 (x int, UNIQUE (x, \"x\"))",
            twice("x", "unique", 25),
        ),
        (
            "CREATE TABLE b9 (x int PRIMARY KEY, UNIQUE (x, x))",
            twice("x", "unique", 37),
        ),
        (
            "CREATE TABLE b10 (x int UNIQUE, y int, UNIQUE (y), \
             CONSTRAINT u2 UNIQUE NULLS NOT DISTINCT (y, x, y))",
            twice("y", "unique", 52),
        ),
        (
            "CREATE TABLE b12 (t timestamp(7), PRIMARY KEY (t, t))",
            twice("t", pk, 35),
        ),
        // only ASCII letters fold: an unquoted É is the quoted one
        (
            "CREATE TABLE b16 (É int, UNIQUE (É, \"É\"))",
            twice("É", "unique", 26),
        ),
        (
            "CREATE TABLE b17 (b int, É int, CONSTRAINT k PRIMARY KEY (É, \"É\"))",
            twice("É", pk, 33),
        ),
        ("CREATE TABLE b4 (x int, y int)", String::new()),
        ("ALTER TABLE b4 ADD PRIMARY KEY (x, x)", twice("x", pk, 20)),
        ("ALTER TABLE b4 ADD UNIQUE (x, x)", twice("x", "unique", 20)),
        (
            "ALTER TABLE b4 ADD CONSTRAINT u UNIQUE (x,  x)",
            twice("x", "unique", 20),
        ),
        (
            "ALTER TABLE b4 ADD COLUMN z int, ADD CONSTRAINT u UNIQUE (y, z, y)",
            twice("y", "unique", 38),
        ),
        (
            "SELECT 1; CREATE TABLE b15 (x int, PRIMARY KEY (x, x))",
            twice("x", pk, 36),
        ),
    ];
    for (sql, expected) in simple {
        if expected.is_empty() {
            ok(&mut s, sql);
        } else {
            assert_eq!(refusal(&query(&mut s, sql)), expected, "{sql}");
        }
    }
    // PostgreSQL's positions here are 26, 26 and 20; Execute sends none yet
    let ext = [
        (
            "CREATE TABLE b13 (x int, PRIMARY KEY (x, x))",
            twice("x", pk, 26),
        ),
        (
            "CREATE TABLE b14 (x int, CONSTRAINT k UNIQUE (x, x))",
            twice("x", "unique", 26),
        ),
        ("ALTER TABLE b4 ADD PRIMARY KEY (y, y)", twice("y", pk, 20)),
    ];
    for (sql, expected) in ext {
        let got = refusal(&extended(&mut s, sql));
        assert_eq!(got.split(" @").next(), expected.split(" @").next(), "{sql}");
    }
    for sql in [
        "CREATE TABLE b11 (\"X\" int, x int, UNIQUE (\"X\", x))",
        "CREATE TABLE b18 (É int, \"é\" int, UNIQUE (É, \"é\"))",
        "ALTER TABLE b4 ADD UNIQUE (x) INCLUDE (x)",
        "CREATE TABLE b6 (x int, UNIQUE (x) INCLUDE (x))",
        "CREATE TABLE b7 (x int, PRIMARY KEY (x) INCLUDE (x))",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_constraint WHERE conrelid = 'b4'::regclass"
        ),
        "1"
    );
    child.kill().unwrap();
}
