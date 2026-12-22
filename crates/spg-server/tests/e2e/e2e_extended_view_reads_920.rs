//! A SELECT over a view answers the same over the extended protocol as over
//! the simple one, outside a transaction and in one. A parameterless read of
//! a view outside a transaction used to be refused at Execute with
//! `42P01 relation "…" does not exist`. Expected values are PostgreSQL
//! 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_pg_extended::{send_bind_text, send_execute, send_parse, send_sync};
use crate::e2e_table_locks_920::{ok, q, read_reply, unique_dir};
use std::net::TcpStream;

fn extended(s: &mut TcpStream, sql: &str, params: &[&str]) -> Result<Vec<String>, String> {
    send_parse(s, "", sql);
    send_bind_text(s, "", "", params);
    send_execute(s, "");
    send_sync(s);
    read_reply(s).map_err(|(e, _)| e)
}

#[test]
fn a_view_reads_the_same_over_both_protocols() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (x text, n int PRIMARY KEY)",
        "INSERT INTO t VALUES ('a', 1), ('b', 2)",
        "CREATE VIEW v AS SELECT x, n FROM t",
        "CREATE VIEW vv AS SELECT n, x FROM v WHERE n > 1",
        "CREATE VIEW named (label) AS SELECT x FROM t",
        "CREATE MATERIALIZED VIEW m AS SELECT x FROM v",
        "CREATE SCHEMA o",
        "CREATE VIEW o.w AS SELECT x FROM public.t WHERE n = 2",
        "CREATE VIEW fails AS SELECT 1 / (n - 1) AS q FROM t",
        "CREATE VIEW empty AS SELECT x FROM t WHERE false",
    ] {
        ok(&mut s, sql);
    }
    let cases: [(&str, &[&str]); 21] = [
        ("SELECT x FROM v", &["a", "b"]),
        ("SELECT * FROM v", &["a|1", "b|2"]),
        ("SELECT v.* FROM v", &["a|1", "b|2"]),
        ("SELECT x FROM v WHERE x = 'a'", &["a"]),
        ("SELECT n FROM v WHERE n > 1", &["2"]),
        ("SELECT x FROM v ORDER BY n DESC", &["b", "a"]),
        ("SELECT x FROM v ORDER BY n LIMIT 1", &["a"]),
        ("SELECT r.x FROM v AS r", &["a", "b"]),
        ("SELECT v.x FROM v, t WHERE t.n = v.n", &["a", "b"]),
        ("SELECT t.x FROM t JOIN v ON t.n = v.n", &["a", "b"]),
        ("SELECT v.x, vv.x FROM v JOIN vv ON v.n = vv.n", &["b|b"]),
        ("SELECT x FROM vv", &["b"]),
        ("SELECT label FROM named", &["a", "b"]),
        ("SELECT x FROM m", &["a", "b"]),
        ("SELECT x FROM o.w", &["b"]),
        ("SELECT x FROM public.v", &["a", "b"]),
        ("SELECT d.x FROM (SELECT x FROM v) d", &["a", "b"]),
        ("SELECT x, (SELECT count(*) FROM v) FROM v", &["a|2", "b|2"]),
        ("WITH v AS (SELECT 'c' AS x) SELECT x FROM v", &["c"]),
        ("SELECT upper(x) FROM v", &["A", "B"]),
        ("SELECT x FROM empty", &[]),
    ];
    for block in [false, true] {
        for (sql, want) in &cases {
            for wire in ["simple", "extended"] {
                if block {
                    ok(&mut s, "BEGIN");
                }
                let got = match wire {
                    "simple" => q(&mut s, sql),
                    _ => extended(&mut s, sql, &[]),
                };
                if block {
                    ok(&mut s, "COMMIT");
                }
                let want: Vec<String> = want.iter().map(|r| r.to_string()).collect();
                assert_eq!(got, Ok(want), "{wire}, in a block: {block}: {sql}");
            }
        }
    }
    // an alias that is some view's name reads no view
    assert_eq!(
        extended(&mut s, "SELECT q FROM (SELECT 1 AS q) fails", &[]),
        Ok(vec!["1".into()])
    );
    assert_eq!(
        extended(&mut s, "SELECT q FROM (VALUES (1), (2)) fails (q)", &[]),
        Ok(vec!["1".into(), "2".into()])
    );
    assert_eq!(
        extended(&mut s, "SELECT x FROM v WHERE x = $1", &["b"]),
        Ok(vec!["b".into()])
    );
    assert_eq!(
        extended(&mut s, "SELECT x FROM nosuch", &[]),
        Err("42P01 relation \"nosuch\" does not exist".into())
    );
    let _ = child.kill();
    let _ = child.wait();
}
