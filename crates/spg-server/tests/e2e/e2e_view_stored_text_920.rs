//! 9.2.0 — a view is kept as the text of its query, so whatever that text
//! drops the view loses. SPG's text dropped an interval's field
//! (`INTERVAL '1' DAY` read back as one second), a whole numeric's point
//! (`5./2` read back as integer division), a window frame's EXCLUDE, WITH
//! ORDINALITY, ONLY, the column names of `generate_series(…) AS g(n)`, a
//! row lock, and spelled a several-array UNNEST by an internal name. Each
//! view below answers as PostgreSQL 18.6's does, before and after a
//! restart re-reads the text, and the locks and an interval frame read
//! back in PostgreSQL's layout. Expected values are PostgreSQL 18.6's.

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

const SETUP: &[&str] = &[
    "CREATE TABLE w (x int, y int)",
    "INSERT INTO w VALUES (1, 1), (2, 1), (3, 2), (4, 2)",
    "CREATE TABLE par (a int)",
    "CREATE TABLE chi (b int) INHERITS (par)",
    "INSERT INTO par VALUES (1)",
    "INSERT INTO chi VALUES (2, 20)",
    "CREATE TABLE dd (d timestamp)",
    "INSERT INTO dd VALUES ('2020-01-01 00:00'), ('2020-01-01 01:00'), ('2020-01-01 03:00')",
    "CREATE VIEW h1 AS SELECT interval '1' day AS a, interval '90' minute AS c, 5./2 AS d, \
     1e1/4 AS e, pg_typeof(5.)::text AS f",
    "CREATE VIEW h2 AS SELECT x, sum(x) OVER (ORDER BY x ROWS BETWEEN 1 PRECEDING AND \
     1 FOLLOWING EXCLUDE CURRENT ROW) AS s FROM w",
    "CREATE VIEW h3 AS SELECT * FROM generate_series(5, 6) WITH ORDINALITY AS g(n, o)",
    "CREATE VIEW h5 AS SELECT a FROM ONLY par",
    "CREATE VIEW h8 AS SELECT * FROM unnest(array[1, 2], array['a', 'b']) AS u(x, y)",
    "CREATE VIEW h9 AS SELECT * FROM generate_series(1, 2) AS g(n)",
    "CREATE VIEW i1 AS SELECT interval '-1' day AS a, interval '1.5' second AS b, \
     interval '100' hour AS c, interval '13' month AS e, interval '-90' minute AS f",
    "CREATE VIEW i2 AS SELECT d, count(*) OVER (ORDER BY d RANGE BETWEEN interval '90' minute \
     PRECEDING AND interval '1' hour FOLLOWING) AS c FROM dd",
    "CREATE VIEW l1 AS SELECT x FROM w WHERE x = 1 FOR UPDATE",
    "CREATE VIEW l2 AS SELECT x FROM w FOR SHARE SKIP LOCKED",
    "CREATE VIEW l3 AS SELECT x.d FROM dd x, dd y WHERE x.d = y.d LIMIT 1 FOR UPDATE",
    "CREATE TABLE nt (a numeric)",
    "CREATE VIEW n1 AS SELECT 5./2 AS x, 1e3 AS y, 2.0 AS z FROM nt",
];

const ANSWERS: &[(&str, &[&str])] = &[
    (
        "SELECT * FROM h1",
        &["1 day|01:30:00|2.5000000000000000|2.5000000000000000|numeric"],
    ),
    ("SELECT * FROM h2 ORDER BY x", &["1|2", "2|4", "3|6", "4|3"]),
    ("SELECT * FROM h3", &["5|1", "6|2"]),
    ("SELECT * FROM h5", &["1"]),
    ("SELECT * FROM h8", &["1|a", "2|b"]),
    ("SELECT n FROM h9", &["1", "2"]),
    (
        "SELECT * FROM i1",
        &["-1 days|00:00:01.5|100:00:00|1 year 1 mon|-01:30:00"],
    ),
    (
        "SELECT * FROM i2 ORDER BY d",
        &[
            "2020-01-01 00:00:00|2",
            "2020-01-01 01:00:00|2",
            "2020-01-01 03:00:00|1",
        ],
    ),
];

const DEFINITIONS: &[(&str, &str)] = &[
    (
        "n1",
        " SELECT ('5'::numeric / (2)::numeric) AS x,\n    '1000'::numeric AS y,\n    \
         2.0 AS z\n   FROM nt;",
    ),
    (
        "l1",
        " SELECT x\n   FROM w\n  WHERE (x = 1)\n FOR UPDATE OF w;",
    ),
    ("l2", " SELECT x\n   FROM w\n FOR SHARE OF w SKIP LOCKED;"),
    (
        "l3",
        " SELECT x.d\n   FROM dd x,\n    dd y\n  WHERE (x.d = y.d)\n LIMIT 1\n FOR UPDATE OF x\n \
         FOR UPDATE OF y;",
    ),
];

fn check(s: &mut TcpStream, when: &str) {
    for (sql, want) in ANSWERS {
        assert_eq!(rows(s, sql), *want, "{sql} {when}");
    }
    for (view, want) in DEFINITIONS {
        let got = rows(s, &format!("SELECT pg_get_viewdef('{view}')"));
        assert_eq!(got, [*want], "{view} {when}");
    }
    // printed from its stored text, which names no internal function
    let h8 = rows(s, "SELECT pg_get_viewdef('h8')").concat();
    assert!(
        h8.contains("UNNEST(ARRAY[1, 2], ARRAY['a', 'b'])"),
        "{h8} {when}"
    );
}

#[test]
fn a_view_answers_from_its_stored_text_as_postgresql_does() {
    let dir = common::tmp_base().join(format!("spg-e2e-view-text-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("spg.db");
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&db)
        .with_pgwire()
        .spawn();
    let child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in SETUP {
        run(&mut s, sql);
    }
    check(&mut s, "before a restart");
    drop(s);
    drop(child);
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&db)
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    check(&mut s, "after a restart");
}
