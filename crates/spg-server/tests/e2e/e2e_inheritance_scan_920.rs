//! 9.2.0 — an inheritance parent is read and written through every
//! descendant, each once.
//!
//! A query on a parent reached its children but not theirs, so a
//! grandchild's rows were missing from `SELECT` and `count(*)`; and an
//! UPDATE or DELETE reached a table with two parents in the tree once for
//! each, so one UPDATE added twice. Expected values are PostgreSQL
//! 18.6's for the same statements; the rows are read again after a kill,
//! and after a checkpoint and a kill.

use crate::e2e_drop_column_920::{across_restarts, one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn plan(s: &mut std::net::TcpStream, sql: &str) -> String {
    crate::e2e_table_locks_920::ok(s, &format!("EXPLAIN (COSTS OFF) {sql}")).join("\n")
}

#[test]
fn a_parent_reads_and_writes_every_descendant_once() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE g (a int)",
        "CREATE TABLE gc (b int) INHERITS (g)",
        "CREATE TABLE gcc (c int) INHERITS (gc)",
        "CREATE TABLE gx () INHERITS (g)",
        "CREATE TABLE d (x int) INHERITS (gc, gx)",
        "INSERT INTO g VALUES (0)",
        "INSERT INTO gc VALUES (1, 10)",
        "INSERT INTO gcc VALUES (2, 20, 200)",
        "INSERT INTO gx VALUES (3)",
        "INSERT INTO d VALUES (4, 40, 400)",
    ] {
        ok(&mut s, sql);
    }
    let rows = "SELECT string_agg(tableoid::regclass::text || ':' || a, ' ' ORDER BY a) FROM g";
    assert_eq!(one(&mut s, rows), "g:0 gc:1 gcc:2 gx:3 d:4");
    assert_eq!(
        one(&mut s, "SELECT count(*) || '|' || sum(a) FROM g"),
        "5|10"
    );
    assert_eq!(one(&mut s, "SELECT count(*) FROM ONLY g"), "1");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(tableoid::regclass::text || ':' || a || ':' || b, ' ' ORDER BY a) FROM gc"
        ),
        "gc:1:10 gcc:2:20 d:4:40"
    );
    assert_eq!(one(&mut s, "SELECT count(*) FROM gx"), "2");
    assert_eq!(
        ok(&mut s, "UPDATE g SET a = a + 100 WHERE a >= 2 RETURNING a"),
        ["103", "102", "104"].map(String::from)
    );
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, rows), "g:0 gc:1 gcc:102 gx:103 d:104");
    });
    let mut s = reconnect(&dir);
    assert_eq!(
        ok(&mut s, "DELETE FROM g WHERE a = 104 RETURNING a"),
        ["104"]
    );
    // Append order: the parent, then each level of descendants
    assert_eq!(
        ok(&mut s, "UPDATE g SET a = a + 1 RETURNING a"),
        ["1", "2", "104", "103"].map(String::from)
    );
    assert_eq!(
        plan(&mut s, "SELECT * FROM g"),
        "Append\n  ->  Seq Scan on g g_1\n  ->  Seq Scan on gc g_2\n  \
         ->  Seq Scan on gx g_3\n  ->  Seq Scan on gcc g_4\n  ->  Seq Scan on d g_5"
    );
    assert_eq!(plan(&mut s, "SELECT * FROM ONLY g"), "Seq Scan on g");
    assert_eq!(
        plan(&mut s, "SELECT * FROM gc x WHERE a > 1"),
        "Append\n  ->  Seq Scan on gc x_1\n        Filter: (a > 1)\n  \
         ->  Seq Scan on gcc x_2\n        Filter: (a > 1)\n  \
         ->  Seq Scan on d x_3\n        Filter: (a > 1)"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_partition_scan_is_named_as_postgresql_names_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE q (a int, k int) PARTITION BY RANGE (k)",
        "CREATE TABLE q1 PARTITION OF q FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE q2 PARTITION OF q FOR VALUES FROM (10) TO (20)",
        "CREATE TABLE ts (a int, t timestamptz) PARTITION BY RANGE (t)",
        "CREATE TABLE ts1 PARTITION OF ts FOR VALUES FROM ('2026-01-01') TO ('2026-02-01')",
        "CREATE TABLE ts2 PARTITION OF ts FOR VALUES FROM ('2026-02-01') TO ('2026-03-01')",
        "CREATE TABLE ts3 PARTITION OF ts FOR VALUES FROM ('2026-03-01') TO ('2026-04-01')",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        plan(&mut s, "SELECT * FROM q x"),
        "Append\n  ->  Seq Scan on q1 x_1\n  ->  Seq Scan on q2 x_2"
    );
    // the nodes, not the filters: PG prints the literal as a typed constant
    let nodes = |s: &mut std::net::TcpStream, sql: &str| {
        let p = plan(s, sql);
        let kept: Vec<&str> = p
            .lines()
            .filter(|l| !l.trim_start().starts_with("Filter:"))
            .collect();
        kept.join("\n")
    };
    assert_eq!(
        nodes(&mut s, "SELECT a FROM ts WHERE t >= '2026-02-01'"),
        "Append\n  ->  Seq Scan on ts2 ts_1\n  ->  Seq Scan on ts3 ts_2"
    );
    // one partition left is scanned alone, under the parent's name
    assert_eq!(
        nodes(&mut s, "SELECT a FROM ts WHERE t = '2026-03-05'"),
        "Seq Scan on ts3 ts"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
