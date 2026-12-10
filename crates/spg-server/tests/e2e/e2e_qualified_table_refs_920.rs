//! 9.2.0 — a FROM item written `schema.table` without an alias is
//! referred to by the table's name, as on PostgreSQL.
//!
//! `SELECT p.id FROM s.p` answered `missing FROM-clause entry for table
//! "p"`, and so did `s.p.id`, a join's `ON c.pid = p.id`, a correlated
//! subquery, `p.*`, an UPDATE or DELETE naming its target that way, and a
//! view defined that way could not be created. Each level of a statement
//! resolves the name against its own FROM items first, then the outer
//! ones. Expected values are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{ok, q_full, unique_dir};

fn setup(s: &mut std::net::TcpStream) {
    for sql in [
        "CREATE SCHEMA s",
        "CREATE SCHEMA x",
        "CREATE TABLE s.p (id int, v int)",
        "CREATE TABLE x.p (id int, w int)",
        "CREATE TABLE s.c (pid int, n int)",
        "INSERT INTO s.p VALUES (1, 10), (2, 20)",
        "INSERT INTO x.p VALUES (1, 100)",
        "INSERT INTO s.c VALUES (1, 5), (2, 6)",
    ] {
        ok(s, sql);
    }
}

#[test]
fn an_unaliased_schema_table_is_named_by_its_table() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    setup(&mut s);
    for (sql, want) in [
        ("SELECT p.id FROM s.p ORDER BY 1", &["1", "2"][..]),
        ("SELECT s.p.id FROM s.p ORDER BY 1", &["1", "2"]),
        (
            "SELECT p.id, c.n FROM s.p JOIN s.c ON c.pid = p.id ORDER BY 1",
            &["1|5", "2|6"],
        ),
        ("SELECT p.* FROM s.p ORDER BY 1", &["1|10", "2|20"]),
        ("SELECT count(*) FROM s.p WHERE p.v > 10", &["1"]),
        (
            "SELECT p.id FROM s.p GROUP BY p.id ORDER BY p.id",
            &["1", "2"],
        ),
        ("SELECT sum(p.v) FROM s.p", &["30"]),
        (
            "SELECT (SELECT max(c.n) FROM s.c WHERE c.pid = p.id) FROM s.p ORDER BY 1",
            &["5", "6"],
        ),
        (
            "SELECT p.id FROM s.p WHERE EXISTS (SELECT 1 FROM s.c WHERE c.pid = p.id) ORDER BY 1",
            &["1", "2"],
        ),
        (
            "SELECT p.id FROM s.p WHERE p.v IN (SELECT p.w / 10 FROM x.p) ORDER BY 1",
            &["1"],
        ),
        (
            "SELECT a.id, p.w FROM s.p a JOIN x.p ON p.id = a.id",
            &["1|100"],
        ),
        (
            "WITH w AS (SELECT p.id FROM s.p) SELECT w.id FROM w ORDER BY 1",
            &["1", "2"],
        ),
        (
            "SELECT q.id FROM (SELECT p.id FROM s.p) q ORDER BY 1",
            &["1", "2"],
        ),
        ("SELECT p.id FROM s.p ORDER BY p.v DESC LIMIT 1", &["2"]),
        (
            "SELECT DISTINCT ON (p.id) p.id FROM s.p ORDER BY p.id",
            &["1", "2"],
        ),
        (
            "SELECT p.id FROM s.p UNION SELECT p.id FROM x.p ORDER BY 1",
            &["1", "2"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    for sql in [
        "UPDATE s.p SET v = p.v + 1 WHERE p.id = 1",
        "DELETE FROM s.c WHERE c.n = 6",
        "INSERT INTO s.c SELECT p.id, p.v FROM s.p WHERE p.id = 2",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, "SELECT id, v FROM s.p ORDER BY 1"),
        ["1|11", "2|20"]
    );
    assert_eq!(
        ok(&mut s, "DELETE FROM s.c WHERE c.n = 20 RETURNING c.pid"),
        ["2"]
    );
    assert_eq!(one(&mut s, "SELECT count(*) FROM s.c"), "1");
    ok(&mut s, "EXPLAIN SELECT p.id FROM s.p WHERE p.v > 1");
    // two unaliased items share the name: never one picked silently
    assert_eq!(
        err(&mut s, "SELECT p.id FROM s.p, x.p WHERE false"),
        "42P09 table reference \"p\" is ambiguous"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A view and a materialized view defined that way are created and read
/// the same after restarts.
#[test]
fn a_view_may_name_an_unaliased_schema_table_by_its_table() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    setup(&mut s);
    ok(
        &mut s,
        "CREATE VIEW s.v AS SELECT p.id, c.n FROM s.p JOIN s.c ON c.pid = p.id",
    );
    ok(
        &mut s,
        "CREATE MATERIALIZED VIEW s.mv AS SELECT p.id FROM s.p WHERE p.v > 10",
    );
    let check = |s: &mut std::net::TcpStream| {
        assert_eq!(ok(s, "SELECT id, n FROM s.v ORDER BY 1"), ["1|5", "2|6"]);
        assert_eq!(ok(s, "SELECT id FROM s.mv"), ["2"]);
    };
    let mut child = across_restarts(&dir, child, check);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The table's name reaches the whole row, a source of UPDATE … FROM and an
/// EXPLAIN node; a schema written before it must be the item's own.
#[test]
fn an_unaliased_schema_table_is_named_by_its_table_everywhere() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    setup(&mut s);
    for (sql, want) in [
        ("SELECT p FROM s.p ORDER BY id", &["(1,10)", "(2,20)"][..]),
        (
            "SELECT row_to_json(p) FROM s.p ORDER BY id",
            &["{\"id\":1,\"v\":10}", "{\"id\":2,\"v\":20}"],
        ),
        (
            "SELECT p, c.n FROM s.p JOIN s.c ON c.pid = p.id ORDER BY p.id",
            &["(1,10)|5", "(2,20)|6"],
        ),
        ("SELECT 1 FROM s.p, x.p WHERE false", &[]),
        ("EXPLAIN (COSTS OFF) SELECT * FROM s.p", &["Seq Scan on p"]),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        err(&mut s, "SELECT x.p.id FROM s.p WHERE false"),
        "42P01 invalid reference to FROM-clause entry for table \"p\""
    );
    ok(&mut s, "UPDATE s.c SET n = p.v FROM s.p WHERE c.pid = p.id");
    assert_eq!(
        ok(&mut s, "SELECT pid, n FROM s.c ORDER BY 1"),
        ["1|10", "2|20"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// `FROM t, public.t` with `t` reached through the search path reads the
/// `t` the current path reaches each time the same text is sent, as on
/// PostgreSQL 18.6 (2 under `s2, public`, 1 under `s3, public`). A
/// connection's parse cache kept the reading of the first path, and a
/// schema-written qualifier checked under one path order was kept for the
/// other.
#[test]
fn a_repeated_text_reads_the_table_the_current_path_reaches() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE SCHEMA s3",
        "CREATE TABLE t (v int, w text)",
        "CREATE TABLE s2.t (v int)",
        "CREATE TABLE s3.t (v int)",
        "INSERT INTO t VALUES (1, 'a'), (2, 'b')",
        "INSERT INTO s2.t VALUES (2), (10)",
        "INSERT INTO s3.t VALUES (30)",
    ] {
        ok(&mut s, sql);
    }
    let sql = "SELECT count(*) FROM t, public.t WHERE public.t.v = 1";
    for (path, want) in [
        ("s2, public", "2"),
        ("s3, public", "1"),
        ("s2, public", "2"),
    ] {
        ok(&mut s, &format!("SET search_path = {path}"));
        assert_eq!(one(&mut s, sql), want, "{path}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// One text under `public, s2`, then `s2, public`, twice over, each answer
/// PostgreSQL 18.6's for the path it runs under: under `s2, public` SPG
/// answered `sum(public.t.v)` from `s2.t` (23) where PostgreSQL refuses it.
#[test]
fn one_text_under_either_path_order() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE SCHEMA s3",
        "CREATE TABLE t (v int, w text)",
        "CREATE TABLE s2.t (v int)",
        "CREATE TABLE s3.t (v int)",
        "INSERT INTO t VALUES (1, 'a'), (2, 'b')",
        "INSERT INTO s2.t VALUES (2), (10), (11)",
        "INSERT INTO s3.t VALUES (30), (2), (2)",
    ] {
        ok(&mut s, sql);
    }
    let invalid = "42P01 invalid reference to FROM-clause entry for table \"t\"";
    // each statement, its answer under `public, s2` and under `s2, public`
    let cases = [
        ("SELECT sum(public.t.v) FROM t", "3", invalid),
        ("SELECT sum(s2.t.v) FROM t", invalid, "23"),
        (
            "SELECT * FROM t, s3.t WHERE s3.t.v = 30 ORDER BY 1",
            "1|a|30,2|b|30",
            "2|30,10|30,11|30",
        ),
        (
            "SELECT count(*), sum(s2.t.v) FROM t, s3.t WHERE s3.t.v = 30",
            invalid,
            "3|23",
        ),
        (
            "SELECT count(*), sum(public.t.v) FROM t, s3.t WHERE s3.t.v = 30",
            "2|3",
            invalid,
        ),
    ];
    let mut wrong = Vec::new();
    for _ in 0..2 {
        for (path, second) in [("public, s2", false), ("s2, public", true)] {
            ok(&mut s, &format!("SET search_path = {path}"));
            for (sql, first_want, second_want) in cases {
                let want = if second { second_want } else { first_want };
                let got = q_full(&mut s, sql).map_or_else(|(e, _)| e, |rows| rows.join(","));
                if got != want {
                    wrong.push(format!("{path}: {sql}\n  want {want}\n  got  {got}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    child.kill().unwrap();
    child.wait().unwrap();
}
