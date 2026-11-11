//! 9.2.0 — a view's SIMILAR TO reads back as PostgreSQL 18.6 shows it,
//! `(b ~ similar_to_escape('ab'::text))`, and NOT SIMILAR TO as `!~`, apart
//! from a written `NOT (… SIMILAR TO …)`. SPG showed its internal call,
//! `__similar_to(b, 'ab')`, so a `pg_dump` of any such view failed to
//! restore. The text a view is stored as keeps the spelling through a
//! restart, and a view stored as the internal call still reads back right.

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

const PLAIN: &str = " SELECT (b ~ similar_to_escape('ab'::text)) AS y,\n    \
    (b !~ similar_to_escape('a%'::text)) AS n,\n    \
    (b ~ similar_to_escape('a#%'::text, '#'::text)) AS e,\n    \
    (b ~ similar_to_escape(p)) AS q,\n    \
    (c ~ similar_to_escape('ab'::text)) AS cc,\n    \
    ((b ~ similar_to_escape('x'::text)) = true) AS cmp,\n    \
    (NOT (b ~ similar_to_escape('x'::text))) AS r,\n    \
    (NOT (b !~ similar_to_escape('x'::text))) AS w\n   \
    FROM ts\n  \
    WHERE ((b ~ similar_to_escape('a%'::text)) AND (b !~ similar_to_escape('z'::text)));";

const PRETTY: &str = " SELECT b ~ similar_to_escape('ab'::text) AS y,\n    \
    b !~ similar_to_escape('a%'::text) AS n,\n    \
    b ~ similar_to_escape('a#%'::text, '#'::text) AS e,\n    \
    b ~ similar_to_escape(p) AS q,\n    \
    c ~ similar_to_escape('ab'::text) AS cc,\n    \
    (b ~ similar_to_escape('x'::text)) = true AS cmp,\n    \
    NOT b ~ similar_to_escape('x'::text) AS r,\n    \
    NOT b !~ similar_to_escape('x'::text) AS w\n   \
    FROM ts\n  \
    WHERE b ~ similar_to_escape('a%'::text) AND b !~ similar_to_escape('z'::text);";

const ANSWERS: [&str; 2] = ["t|f|f|t|f|f|t|f", "f|f|t|f|f|f|t|f"];

#[test]
fn similar_to_reads_back_as_postgresql_shows_it() {
    let dir = common::tmp_base().join(format!("spg-e2e-similar-to-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("spg.db");
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&db)
        .with_pgwire()
        .spawn();
    let child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE ts (b text, c char(4), p text)");
    run(
        &mut s,
        "CREATE VIEW vs AS SELECT b SIMILAR TO 'ab' AS y, b NOT SIMILAR TO 'a%' AS n, \
         b SIMILAR TO 'a#%' ESCAPE '#' AS e, b SIMILAR TO p AS q, c SIMILAR TO 'ab' AS cc, \
         (b SIMILAR TO 'x') = true AS cmp, NOT (b SIMILAR TO 'x') AS r, \
         NOT b NOT SIMILAR TO 'x' AS w FROM ts \
         WHERE b SIMILAR TO 'a%' AND b NOT SIMILAR TO 'z'",
    );
    // the internal call, as a view stored before SIMILAR TO lowered as an
    // operator spells it
    run(
        &mut s,
        "CREATE VIEW vo AS SELECT __similar_to(b, 'ab') AS y FROM ts",
    );
    // a view's column is named from the text it is stored as
    run(
        &mut s,
        "CREATE VIEW vn AS SELECT b SIMILAR TO 'x', b FROM ts",
    );
    run(
        &mut s,
        "INSERT INTO ts VALUES ('ab', 'ab', 'a_'), ('a%', 'x', 'z')",
    );
    let plain = "SELECT pg_get_viewdef('vs'::regclass)";
    let answers = "SELECT y, n, e, q, cc, cmp, r, w FROM vs ORDER BY e, y";
    assert_eq!(rows(&mut s, plain), [PLAIN]);
    assert_eq!(
        rows(&mut s, "SELECT pg_get_viewdef('vs'::regclass, true)"),
        [PRETTY]
    );
    assert_eq!(rows(&mut s, answers), ANSWERS);
    assert_eq!(
        rows(&mut s, "SELECT pg_get_viewdef('vo'::regclass)"),
        [" SELECT (b ~ similar_to_escape('ab'::text)) AS y\n   FROM ts;"]
    );
    assert_eq!(
        rows(&mut s, "SELECT pg_get_viewdef('vn'::regclass)"),
        [" SELECT (b ~ similar_to_escape('x'::text)) AS \"?column?\",\n    b\n   FROM ts;"]
    );
    assert_eq!(rows(&mut s, "SELECT count(\"?column?\") FROM vn"), ["2"]);
    // an operator's column is `?column?`
    assert_eq!(
        rows(
            &mut s,
            "SELECT count(\"?column?\") FROM (SELECT b SIMILAR TO 'x' FROM ts) s"
        ),
        ["2"]
    );
    drop(s);
    drop(child);
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&db)
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    assert_eq!(rows(&mut s, plain), [PLAIN], "after a restart");
    assert_eq!(rows(&mut s, answers), ANSWERS);
}
