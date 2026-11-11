//! 9.2.0 — `~` and `~*` take text on both sides, or a type PostgreSQL 18.6
//! casts to text implicitly (`"char"`, name, varchar). Any other declared type
//! is refused before a row is read, with the operator named and a caret on it:
//! over an empty table and in a view, where SPG answered or created the view,
//! and over rows, where SPG raised its own message. A `"char"` operand was
//! refused once rows arrived; PostgreSQL matches it as text.

use std::net::TcpStream;

use crate::common;
use crate::e2e_error_position_900::{at, open, query, refused, run};

/// The first column of the first `DataRow`, as text.
fn value(s: &mut TcpStream, sql: &str) -> String {
    let msgs = query(s, sql);
    assert!(!msgs.iter().any(|m| m.ty == b'E'), "{sql}: refused");
    let d = msgs.iter().find(|m| m.ty == b'D').expect("a DataRow");
    let len = i32::from_be_bytes([d.body[2], d.body[3], d.body[4], d.body[5]]) as usize;
    String::from_utf8_lossy(&d.body[6..6 + len]).into_owned()
}

#[test]
fn a_regex_match_takes_the_operand_types_postgresql_takes() {
    let dir = common::tmp_base().join(format!("spg-e2e-regex-ops-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(
        &mut s,
        "CREATE TABLE t (a int, b text, c varchar(5), d \"char\", e name, j jsonb)",
    );
    for (sql, op, message) in [
        ("SELECT a ~ '1' FROM t", "~", "integer ~ unknown"),
        ("SELECT * FROM t WHERE a ~ '1'", "~", "integer ~ unknown"),
        (
            "CREATE VIEW v AS SELECT a ~ '1' AS x FROM t",
            "~",
            "integer ~ unknown",
        ),
        ("SELECT 'x' ~* 1", "~*", "unknown ~* integer"),
        ("SELECT b ~ a FROM t", "~", "text ~ integer"),
        ("SELECT j ~ 'a' FROM t", "~", "jsonb ~ unknown"),
    ] {
        let (code, msg, pos) = refused(&mut s, sql);
        assert_eq!(
            (code.as_str(), msg.as_str(), pos),
            (
                "42883",
                format!("operator does not exist: {message}").as_str(),
                Some(at(sql, op))
            ),
            "{sql}"
        );
    }
    run(&mut s, "INSERT INTO t VALUES (1, 'x', 'x', 'x', 'x', '{}')");
    for sql in [
        "SELECT b ~ c FROM t",
        "SELECT c ~ b FROM t",
        "SELECT d ~ 'x' FROM t",
        "SELECT e ~ 'x' FROM t",
        "SELECT d ~* 'X' FROM t",
    ] {
        assert_eq!(value(&mut s, sql), "t", "{sql}");
    }
}
