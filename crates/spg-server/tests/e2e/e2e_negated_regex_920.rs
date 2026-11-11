//! 9.2.0 — `a !~ b` and a written `NOT (a ~ b)` stay apart, as PostgreSQL
//! 18.6 keeps them: a refusal names `!~` with the caret on it, and a view
//! shows each spelling as written, through a restart's reload too. SPG
//! lowered both onto the same `NOT`, named `~` in the refusal, and showed
//! the written `NOT (b ~ 'x')` as `b !~ 'x'`.

use std::net::TcpStream;

use crate::common;
use crate::e2e_error_position_900::{at, open, query, refused, run};

/// Each `DataRow`'s columns joined with `|`.
fn rows(s: &mut TcpStream, sql: &str) -> Vec<String> {
    let msgs = query(s, sql);
    assert!(!msgs.iter().any(|m| m.ty == b'E'), "{sql}: refused");
    msgs.iter()
        .filter(|m| m.ty == b'D')
        .map(|d| {
            let n = u16::from_be_bytes([d.body[0], d.body[1]]) as usize;
            let (mut at, mut cols) = (2, Vec::new());
            for _ in 0..n {
                let len = i32::from_be_bytes(d.body[at..at + 4].try_into().unwrap()) as usize;
                cols.push(String::from_utf8_lossy(&d.body[at + 4..at + 4 + len]).into_owned());
                at += 4 + len;
            }
            cols.join("|")
        })
        .collect()
}

const VIEW: &str = " SELECT (b !~ 'x'::text) AS p,\n    (b !~* 'x'::text) AS q,\n    \
                    (NOT (b ~ 'x'::text)) AS r,\n    (NOT (b ~* 'x'::text)) AS s,\n    \
                    (b ~ 'x'::text) AS u,\n    (NOT (b !~ 'x'::text)) AS w\n   FROM t;";

#[test]
fn a_negated_regex_match_stays_apart_from_a_written_not() {
    let dir = common::tmp_base().join(format!("spg-e2e-negated-regex-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("spg.db");
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&db)
        .with_pgwire()
        .spawn();
    let child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE t (a int, b text)");
    for (sql, message) in [
        ("SELECT a !~ '1' FROM t", "integer !~ unknown"),
        ("SELECT a !~* '1' FROM t", "integer !~* unknown"),
        ("SELECT b !~ a FROM t", "text !~ integer"),
    ] {
        let (code, msg, pos) = refused(&mut s, sql);
        assert_eq!(
            (code.as_str(), msg.as_str(), pos),
            (
                "42883",
                format!("operator does not exist: {message}").as_str(),
                Some(at(sql, "!~"))
            ),
            "{sql}"
        );
    }
    run(
        &mut s,
        "CREATE VIEW v1 AS SELECT b !~ 'x' AS p, b !~* 'x' AS q, NOT (b ~ 'x') AS r, \
         NOT (b ~* 'x') AS s, b ~ 'x' AS u, NOT b !~ 'x' AS w FROM t",
    );
    run(&mut s, "INSERT INTO t VALUES (1, 'x'), (2, 'y')");
    let def = "SELECT pg_get_viewdef('v1'::regclass)";
    let answers = "SELECT p, q, r, s, u, w FROM v1 ORDER BY p";
    assert_eq!(rows(&mut s, def), [VIEW]);
    assert_eq!(rows(&mut s, answers), ["f|f|f|f|t|t", "t|t|t|t|f|f"]);
    drop(s);
    drop(child);
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&db)
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    assert_eq!(rows(&mut s, def), [VIEW], "after a restart");
    assert_eq!(rows(&mut s, answers), ["f|f|f|f|t|t", "t|t|t|t|f|f"]);
}
