//! 9.2.0 — the values a statement writes through a view, a row written
//! into a column of a composite type, and a parameter whose type the
//! statement declares are made to fit their columns, or refused, before
//! any row is read, as on PostgreSQL. SPG wrote through a view without
//! converting (`2` into a text column was refused, `a + 1.6` matched no
//! row), reported a row of the wrong shape as a storage type mismatch,
//! and took a declared parameter type only for VALUES in PREPARE.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{PgMessage, field, query, read_until_ready, send_msg};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

/// `(message, detail, position)` of the error `msgs` carry.
fn refusal(msgs: &[PgMessage], sql: &str) -> (String, Option<String>, Option<String>) {
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    let m = field(&e.body, b'M').expect("a message");
    (m, field(&e.body, b'D'), field(&e.body, b'P'))
}

fn at(sql: &str, text: &str) -> Option<String> {
    Some((sql.find(text).expect(text) + 1).to_string())
}

#[test]
fn a_view_takes_values_as_its_table_does() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE g3 (a int, b text, j jsonb)",
        "CREATE VIEW gv AS SELECT a, b, j FROM g3",
        "INSERT INTO gv (a, b) VALUES (1, 2)",
        "UPDATE gv SET a = a + 1.6, b = 7",
        "UPDATE gv SET b = a",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT a || '|' || b FROM g3"), "3|3");
    for sql in [
        "UPDATE gv SET a = 5",
        "UPDATE gv SET b = gv.a + 0.5",
        "UPDATE gv v SET a = v.a + 1.5",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT a || '|' || b FROM g3"), "7|5.5");
    ok(&mut s, "UPDATE gv SET b = gv.a");
    assert_eq!(one(&mut s, "SELECT b FROM g3"), "7");
    ok(&mut s, "DELETE FROM gv WHERE gv.a = 7");
    assert_eq!(one(&mut s, "SELECT count(*) FROM g3"), "0");
    for (sql, msg, pointed) in [
        (
            "INSERT INTO gv (a) VALUES (true)",
            "column \"a\" is of type integer but expression is of type boolean",
            "true",
        ),
        (
            "UPDATE gv SET a = now()",
            "column \"a\" is of type integer but expression is of type timestamp with time zone",
            "now()",
        ),
        (
            "UPDATE gv SET a = a > 1",
            "column \"a\" is of type integer but expression is of type boolean",
            "a > 1",
        ),
        (
            "UPDATE gv SET a = NOT true",
            "column \"a\" is of type integer but expression is of type boolean",
            "NOT",
        ),
        (
            "UPDATE gv SET a = j ->> 'k'",
            "column \"a\" is of type integer but expression is of type text",
            "j ->>",
        ),
    ] {
        let (m, _, p) = refusal(&query(&mut s, sql), sql);
        assert_eq!((m.as_str(), p), (msg, at(sql, pointed)), "{sql}");
    }
    // an operator whose result type depends on its operands is left to
    // the column: a date minus a date is an integer
    ok(&mut s, "CREATE TABLE g6 (a int, d date)");
    ok(&mut s, "INSERT INTO g6 VALUES (1, '2020-01-02')");
    ok(&mut s, "UPDATE g6 SET a = d - '2019-12-01'::date");
    assert_eq!(one(&mut s, "SELECT a FROM g6"), "32");
    let _ = child.kill();
}

#[test]
fn a_row_must_fit_its_composite_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE pair AS (x int, y int)",
        "CREATE TABLE g2 (p pair)",
        "INSERT INTO g2 VALUES (ROW(1.5, 2.5))",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT p::text FROM g2"), "(2,3)");
    let cast = "cannot cast type record to pair";
    let many = Some("Input has too many columns.");
    let first = Some("Cannot cast type timestamp with time zone to integer in column 1.");
    for (sql, msg, detail, pointed) in [
        ("SELECT ROW(1,2,3)::pair", cast, many, "::"),
        (
            "SELECT ROW(1)::pair",
            cast,
            Some("Input has too few columns."),
            "::",
        ),
        ("SELECT ROW(now(), 1)::pair", cast, first, "::"),
        (
            "INSERT INTO g2 VALUES (ROW(now(), 2))",
            cast,
            first,
            "now()",
        ),
        ("INSERT INTO g2 VALUES (ROW(1, 2, 3))", cast, many, "ROW"),
        (
            "UPDATE g2 SET p = ROW(1, now())",
            cast,
            Some("Cannot cast type timestamp with time zone to integer in column 2."),
            "now()",
        ),
        (
            "SELECT ROW('a', 1)::pair",
            "invalid input syntax for type integer: \"a\"",
            None,
            "'a'",
        ),
    ] {
        let (m, d, p) = refusal(&query(&mut s, sql), sql);
        assert_eq!(
            (m.as_str(), d.as_deref(), p),
            (msg, detail, at(sql, pointed)),
            "{sql}"
        );
    }
    let _ = child.kill();
}

/// Parse `sql` declaring `oids` for its parameters, then Sync.
fn parse_declared(s: &mut TcpStream, sql: &str, oids: &[u32]) -> Vec<PgMessage> {
    let mut parse = b"\0".to_vec();
    parse.extend_from_slice(sql.as_bytes());
    parse.push(0);
    parse.extend_from_slice(&u16::try_from(oids.len()).unwrap().to_be_bytes());
    for o in oids {
        parse.extend_from_slice(&o.to_be_bytes());
    }
    send_msg(s, b'P', &parse);
    send_msg(s, b'S', &[]);
    read_until_ready(s)
}

#[test]
fn a_declared_parameter_type_must_fit_its_column() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE g4 (a int, d date)");
    let sql = "PREPARE p5(timestamptz) AS INSERT INTO g4 (a) SELECT $1";
    let (m, _, p) = refusal(&query(&mut s, sql), sql);
    assert_eq!(
        (m.as_str(), p),
        (
            "column \"a\" is of type integer but expression is of type timestamp with time zone",
            at(sql, "$1")
        )
    );
    let sql = "INSERT INTO g4 (d) VALUES ($1)";
    let (m, _, p) = refusal(&parse_declared(&mut s, sql, &[23]), sql);
    assert_eq!(
        (m.as_str(), p),
        (
            "column \"d\" is of type date but expression is of type integer",
            at(sql, "$1")
        )
    );
    let msgs = parse_declared(&mut s, sql, &[1082]);
    assert!(msgs.iter().any(|m| m.ty == b'1'), "a date parameter fits");
    let sql = "INSERT INTO g4 (a, d) VALUES ($1, $2)";
    let msgs = parse_declared(&mut s, sql, &[0, 1082]);
    assert!(
        msgs.iter().any(|m| m.ty == b'1'),
        "an undeclared type is inferred"
    );
    let _ = child.kill();
}
