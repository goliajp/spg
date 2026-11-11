//! 9.2.0 — `~`, `~*` and SIMILAR TO match a char(n) operand padded, as
//! PostgreSQL 18.6's bpchar operators do, while `regexp_like(c, p)` and a
//! char(n) pattern take text, stripped. SPG stripped the operand everywhere,
//! so `'ab'::char(4) ~ 'ab$'` answered true where PostgreSQL answers false;
//! a literal pattern compiled once kept the padding, so `regexp_like(c, …)`
//! answered the other way on that path.

use std::net::TcpStream;

use crate::common;
use crate::e2e_error_position_900::{open, query, run};

/// The first column of each `DataRow`, as text.
fn column(s: &mut TcpStream, sql: &str) -> Vec<String> {
    let msgs = query(s, sql);
    assert!(!msgs.iter().any(|m| m.ty == b'E'), "{sql}: refused");
    msgs.iter()
        .filter(|m| m.ty == b'D')
        .map(|d| {
            let len = i32::from_be_bytes([d.body[2], d.body[3], d.body[4], d.body[5]]) as usize;
            String::from_utf8_lossy(&d.body[6..6 + len]).into_owned()
        })
        .collect()
}

#[test]
fn a_char_operand_matches_padded_under_the_operators() {
    let dir = common::tmp_base().join(format!("spg-e2e-bpchar-regex-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE t (c char(4), p text, q char(6))");
    run(
        &mut s,
        "INSERT INTO t VALUES ('ab', 'ab  $', 'b  '), ('abcd', 'cd$', 'x')",
    );
    for (expr, want) in [
        // a literal pattern, compiled once
        ("c ~ 'ab$'", ["f", "f"]),
        ("c ~ 'ab  $'", ["t", "f"]),
        ("c !~ ' '", ["f", "t"]),
        ("c ~* 'AB  $'", ["t", "f"]),
        ("regexp_like(c, 'ab  $')", ["f", "f"]),
        ("regexp_like(c, 'ab$')", ["t", "f"]),
        // a pattern read per row
        ("c ~ p", ["t", "t"]),
        ("c ~ ('ab' || '  $')", ["t", "f"]),
        ("regexp_like(c, p)", ["f", "t"]),
        ("c ~ q", ["t", "f"]),
        // SIMILAR TO
        ("c SIMILAR TO 'ab'", ["f", "f"]),
        ("c SIMILAR TO 'ab  '", ["t", "f"]),
        ("c SIMILAR TO p", ["f", "f"]),
    ] {
        let sql = format!("SELECT {expr} FROM t ORDER BY c");
        assert_eq!(column(&mut s, &sql), want, "{sql}");
    }
    // a WHERE predicate with a literal pattern takes the compiled path
    for (cond, want) in [
        ("c ~ ' $'", "1"),
        ("c ~ 'ab$'", "0"),
        ("regexp_like(c, 'ab  $')", "0"),
        ("regexp_like(c, 'ab$')", "1"),
    ] {
        let sql = format!("SELECT count(*) FROM t WHERE {cond}");
        assert_eq!(column(&mut s, &sql), [want], "{sql}");
    }
}
