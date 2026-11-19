//! 9.2.0 — a comparison of two types no operator takes is refused before
//! a row is read, as PostgreSQL 18.6 refuses it at parse analysis.
//!
//! SPG refused `d = i` (a date and an integer) only when it compared a
//! row: over an empty table it answered no rows, and over the extended
//! protocol the refusal came at Execute with no position.

use crate::common;
use crate::e2e_pg_extended::{
    local_spawn, open, read_until_ready, send_msg, send_parse, send_query, send_sync, unique_tmpdir,
};

/// The SQLSTATE and position (1-based) of the error `msgs` hold, if any.
fn error(msgs: &[crate::e2e_pg_extended::PgMessage]) -> Option<(String, Option<usize>)> {
    let e = msgs.iter().find(|m| m.ty == b'E')?;
    let mut code = String::new();
    let mut pos = None;
    for f in e.body.split(|b| *b == 0).filter(|f| !f.is_empty()) {
        let text = String::from_utf8_lossy(&f[1..]).into_owned();
        match f[0] {
            b'C' => code = text,
            b'P' => pos = text.parse().ok(),
            _ => {}
        }
    }
    Some((code, pos))
}

pub(crate) fn simple(s: &mut std::net::TcpStream, sql: &str) -> Option<(String, Option<usize>)> {
    send_query(s, sql);
    error(&read_until_ready(s))
}

fn parse(s: &mut std::net::TcpStream, sql: &str) -> Option<(String, Option<usize>)> {
    send_parse(s, "", sql);
    send_msg(s, b'D', b"S\0");
    send_sync(s);
    error(&read_until_ready(s))
}

/// Where PostgreSQL puts the caret: under the comparison's operator.
fn at(sql: &str, op: &str) -> Option<usize> {
    Some(sql.find(&format!(" {op} ")).unwrap() + 2)
}

#[test]
fn a_comparison_no_operator_takes_is_refused_before_a_row() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    assert_eq!(
        simple(&mut s, "CREATE TABLE t (i int, b bigint, d date, s text)"),
        None
    );
    let refused = |s: &str, op: &str| Some((String::from("42883"), at(s, op)));
    for (sql, op) in [
        ("SELECT * FROM t WHERE d = 1 - 1", "="),
        ("SELECT * FROM t WHERE d = i", "="),
        ("SELECT * FROM t WHERE d > i + 1", ">"),
        ("SELECT * FROM t WHERE s = 5", "="),
    ] {
        assert_eq!(simple(&mut s, sql), refused(sql, op), "{sql}");
        assert_eq!(parse(&mut s, sql), refused(sql, op), "{sql} parsed");
    }
    // and in an UPDATE or DELETE
    for (sql, op) in [
        ("DELETE FROM t WHERE d = i", "="),
        ("UPDATE t SET s = 'x' WHERE d > i + 1", ">"),
    ] {
        assert_eq!(simple(&mut s, sql), refused(sql, op), "{sql}");
        assert_eq!(parse(&mut s, sql), refused(sql, op), "{sql} parsed");
    }
    // a parameter is of the type it is deduced to have
    for sql in [
        "SELECT * FROM t WHERE d = $1 - 1",
        "SELECT * FROM t WHERE d = $1::int",
    ] {
        assert_eq!(parse(&mut s, sql), refused(sql, "="), "{sql}");
    }
    // and what PostgreSQL takes stands
    for sql in [
        "SELECT * FROM t WHERE d = '2026-01-01'",
        "SELECT * FROM t WHERE i = 1.5",
        "SELECT * FROM t WHERE i = b",
        "SELECT * FROM t WHERE d < now()",
        "SELECT * FROM t WHERE s = 'x'",
        "SELECT * FROM t WHERE d = $1",
        "SELECT * FROM t WHERE i > $1 + 1",
        "UPDATE t SET i = 1 WHERE d = '2026-01-01'",
    ] {
        assert_eq!(parse(&mut s, sql), None, "{sql}");
        if !sql.contains('$') {
            assert_eq!(simple(&mut s, sql), None, "{sql}");
        }
    }
}
