//! 9.2.0 — a view over a set operation whose first arm has an unaliased
//! expression (`count(*)`, `1`) reads back as PostgreSQL 18.6 lays it out,
//! each column named by its implicit name and a later arm naming one only
//! where its own name differs. SPG gave such a view up and printed its
//! stored text, where `count(*)` read `count_star()`, a function PostgreSQL
//! does not have, so a `pg_dump` of the view failed to restore. Expected
//! texts are PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::common;
use crate::e2e_error_position_900::{open, query, run};

/// The one value a one-column, one-row answer holds.
fn one(s: &mut TcpStream, sql: &str) -> String {
    let msgs = query(s, sql);
    assert!(!msgs.iter().any(|m| m.ty == b'E'), "{sql}: refused");
    let d = msgs.iter().find(|m| m.ty == b'D').expect("a DataRow");
    let len = i32::from_be_bytes([d.body[2], d.body[3], d.body[4], d.body[5]]) as usize;
    String::from_utf8_lossy(&d.body[6..6 + len]).into_owned()
}

#[test]
fn a_set_operation_view_names_its_columns_as_postgresql_does() {
    let dir = common::tmp_base().join(format!("spg-e2e-viewdef-setops-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE t (k int, v int, s text)");
    for (view, body, want) in [
        ("c1", "SELECT count(*) FROM t UNION SELECT 1", "C1"),
        ("c5", "SELECT 1 UNION SELECT 2", "C5"),
        (
            "c6",
            "SELECT k + 1, count(*) FROM t GROUP BY k UNION ALL SELECT 1, 2",
            "C6",
        ),
        (
            "d1",
            "SELECT k, count(*) FROM t GROUP BY k HAVING count(*) > 1 AND max(v) > k \
             UNION SELECT 1, 2",
            "D1",
        ),
        (
            "d2",
            "SELECT s, k FROM t GROUP BY s, k UNION ALL SELECT 'x', 2 ORDER BY 1",
            "D2",
        ),
    ] {
        run(&mut s, &format!("CREATE VIEW {view} AS {body}"));
        let got = one(&mut s, &format!("SELECT pg_get_viewdef('{view}')"));
        assert_eq!(got, expected(want), "{view}");
    }
    // a view laid out from its stored text still names count(*) as such
    run(&mut s, "CREATE VIEW c2 AS SELECT count(*) FROM t LIMIT 1");
    let got = one(&mut s, "SELECT pg_get_viewdef('c2')");
    assert!(
        got.contains("count(*)") && !got.contains("count_star"),
        "{got}"
    );
}

fn expected(name: &str) -> &'static str {
    match name {
        "C1" => " SELECT count(*) AS count\n   FROM t\nUNION\n SELECT 1 AS count;",
        "C5" => " SELECT 1 AS \"?column?\"\nUNION\n SELECT 2;",
        "C6" => {
            " SELECT (t.k + 1) AS \"?column?\",\n    count(*) AS count\n   FROM t\n  GROUP BY t.k\nUNION ALL\n SELECT 1,\n    2 AS count;"
        }
        "D1" => {
            " SELECT t.k,\n    count(*) AS count\n   FROM t\n  GROUP BY t.k\n HAVING ((count(*) > 1) AND (max(t.v) > t.k))\nUNION\n SELECT 1 AS k,\n    2 AS count;"
        }
        _ => {
            " SELECT t.s,\n    t.k\n   FROM t\n  GROUP BY t.s, t.k\nUNION ALL\n SELECT 'x'::text AS s,\n    2 AS k\n  ORDER BY 1;"
        }
    }
}
