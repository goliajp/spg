//! 9.2.0 — DISTINCT ON keeps its keys in the text a view is stored as, and
//! a view with DISTINCT, OFFSET or LIMIT reads back as PostgreSQL 18.6 lays
//! it out. SPG stored `SELECT DISTINCT ON (k) …` as `SELECT DISTINCT …`, so
//! the view answered every distinct row instead of one per `k`; and it gave
//! up laying out such views, printing their stored text. Expected values are
//! PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::common;
use crate::e2e_error_position_900::{open, query, run};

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

#[test]
fn a_distinct_on_view_keeps_its_keys_through_a_restart() {
    let dir = common::tmp_base().join(format!("spg-e2e-distinct-on-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("spg.db");
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&db)
        .with_pgwire()
        .spawn();
    let child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TABLE t (k int, v int)",
        "INSERT INTO t VALUES (1, 10), (1, 20), (2, 5), (2, 7)",
        "CREATE VIEW e5 AS SELECT DISTINCT ON (k) k, v FROM t ORDER BY k, v DESC",
        "CREATE VIEW e9 AS SELECT * FROM (SELECT DISTINCT ON (k) k, v FROM t ORDER BY k, v) s",
    ] {
        run(&mut s, sql);
    }
    let answers = |s: &mut TcpStream| {
        let mut out = rows(s, "SELECT * FROM e5");
        out.extend(rows(s, "SELECT * FROM e9 ORDER BY k"));
        out
    };
    let want = ["1|20", "2|7", "1|10", "2|5"];
    assert_eq!(answers(&mut s), want);
    drop(s);
    drop(child);
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&db)
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    assert_eq!(answers(&mut s), want, "after a restart");
}

#[test]
fn a_distinct_or_limited_view_is_laid_out_as_postgresql_does() {
    let dir = common::tmp_base().join(format!("spg-e2e-viewdef-limits-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE t (k int, v int, s text)");
    for (n, (body, want)) in [
        ("SELECT DISTINCT k, v FROM t", " SELECT DISTINCT k,\n    v\n   FROM t;"),
        ("SELECT k FROM t LIMIT 3", " SELECT k\n   FROM t\n LIMIT 3;"),
        ("SELECT k FROM t ORDER BY k LIMIT 3 OFFSET 2", " SELECT k\n   FROM t\n  ORDER BY k\n OFFSET 2\n LIMIT 3;"),
        ("SELECT k FROM t OFFSET 5", " SELECT k\n   FROM t\n OFFSET 5;"),
        ("SELECT DISTINCT ON (k) k, v FROM t ORDER BY k, v DESC", " SELECT DISTINCT ON (k) k,\n    v\n   FROM t\n  ORDER BY k, v DESC;"),
        ("SELECT k FROM t FETCH FIRST 2 ROWS ONLY", " SELECT k\n   FROM t\n LIMIT 2;"),
        ("SELECT k FROM t ORDER BY k FETCH FIRST 2 ROWS WITH TIES", " SELECT k\n   FROM t\n  ORDER BY k\n FETCH FIRST (2) ROWS WITH TIES;"),
        ("SELECT DISTINCT k FROM t WHERE v > 1 GROUP BY k HAVING count(*) > 0 ORDER BY k LIMIT 1", " SELECT DISTINCT k\n   FROM t\n  WHERE (v > 1)\n  GROUP BY k\n HAVING (count(*) > 0)\n  ORDER BY k\n LIMIT 1;"),
    ]
    .into_iter()
    .enumerate()
    {
        run(&mut s, &format!("CREATE VIEW e{n} AS {body}"));
        let got = rows(&mut s, &format!("SELECT pg_get_viewdef('e{n}')"));
        assert_eq!(got, [want], "{body}");
    }
    // a set operation's own ORDER BY and LIMIT follow its last arm
    for (view, body, want) in [
        (
            "f1",
            "SELECT k FROM t UNION SELECT v FROM t ORDER BY 1 LIMIT 2",
            " SELECT t.k\n   FROM t\nUNION\n SELECT t.v AS k\n   FROM t\n  ORDER BY 1\n LIMIT 2;",
        ),
        (
            "f3",
            "SELECT DISTINCT k FROM t UNION ALL SELECT v FROM t OFFSET 1",
            " SELECT DISTINCT t.k\n   FROM t\nUNION ALL\n SELECT t.v AS k\n   FROM t\n OFFSET 1;",
        ),
    ] {
        run(&mut s, &format!("CREATE VIEW {view} AS {body}"));
        assert_eq!(
            rows(&mut s, &format!("SELECT pg_get_viewdef('{view}')")),
            [want]
        );
    }
    // an arm in parentheses with a LIMIT of its own is printed from the
    // stored text, and keeps its LIMIT
    run(
        &mut s,
        "CREATE VIEW f2 AS (SELECT k FROM t LIMIT 1) UNION SELECT 1",
    );
    let f2 = rows(&mut s, "SELECT pg_get_viewdef('f2')").concat();
    assert!(f2.contains("LIMIT 1"), "{f2}");
}
