//! 9.2.0 — a cursor over a view or a derived table is on a row of the table
//! beneath, as PostgreSQL's planner reads one through such a subquery; and
//! EXPLAIN shows the one row read. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn through_a_view_or_a_derived_table() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "CREATE TABLE ct (a int PRIMARY KEY, b text)",
        "INSERT INTO ct VALUES (1, 'x'), (2, 'y'), (3, 'z')",
        "CREATE VIEW cv AS SELECT * FROM ct",
        "CREATE VIEW cw AS SELECT b, a FROM ct WHERE a > 1",
        "CREATE VIEW cr (k, l) AS SELECT a, b FROM ct WHERE a > 1",
        "CREATE TABLE cu (z int)",
        "INSERT INTO cu VALUES (7)",
    ] {
        ok(&mut s, sql);
    }
    for (query, write, want) in [
        (
            "SELECT * FROM cv",
            "DELETE FROM ct WHERE CURRENT OF c RETURNING a",
            "1",
        ),
        (
            "SELECT * FROM cw",
            "UPDATE ct SET b = 'w' WHERE CURRENT OF c RETURNING b",
            "w",
        ),
        (
            "SELECT a FROM (SELECT * FROM ct) s",
            "DELETE FROM ct WHERE CURRENT OF c RETURNING a",
            "1",
        ),
        (
            "SELECT a FROM (SELECT * FROM ct WHERE a > 1) s WHERE a < 3",
            "DELETE FROM ct WHERE CURRENT OF c RETURNING a",
            "2",
        ),
        (
            "SELECT * FROM (SELECT * FROM cw) s",
            "UPDATE ct SET b = 's' WHERE CURRENT OF c RETURNING a || b",
            "2s",
        ),
        (
            "SELECT a FROM (SELECT * FROM ct LIMIT 2) s",
            "DELETE FROM ct WHERE CURRENT OF c RETURNING a",
            "1",
        ),
        (
            "SELECT * FROM ct LIMIT 2",
            "DELETE FROM ct WHERE CURRENT OF c RETURNING a",
            "1",
        ),
        (
            "SELECT * FROM cv FOR UPDATE",
            "UPDATE ct SET b = 'u' WHERE CURRENT OF c RETURNING b",
            "u",
        ),
    ] {
        ok(&mut s, "BEGIN");
        ok(&mut s, &format!("DECLARE c CURSOR FOR {query}"));
        ok(&mut s, "FETCH c");
        assert_eq!(one(&mut s, write), want, "{query}");
        ok(&mut s, "ROLLBACK");
    }
    for (query, fetched, write, want) in [
        (
            "SELECT * FROM cv",
            "1|x",
            "DELETE FROM ct WHERE CURRENT OF c RETURNING a",
            "1",
        ),
        (
            "SELECT * FROM cr",
            "2|y",
            "UPDATE ct SET b = 'r' WHERE CURRENT OF c RETURNING b",
            "r",
        ),
        (
            "SELECT k FROM cr",
            "2",
            "DELETE FROM ct WHERE CURRENT OF c RETURNING a",
            "2",
        ),
        (
            "SELECT * FROM (SELECT * FROM ct) s, (VALUES (1)) v(x) FOR UPDATE OF s",
            "1|x|1",
            "UPDATE ct SET b = 'v' WHERE CURRENT OF c RETURNING a",
            "1",
        ),
    ] {
        ok(&mut s, "BEGIN");
        ok(&mut s, &format!("DECLARE c CURSOR FOR {query}"));
        assert_eq!(one(&mut s, "FETCH c"), fetched, "{query}");
        assert_eq!(one(&mut s, write), want, "{query}");
        ok(&mut s, "ROLLBACK");
    }
    for (query, write, refusal) in [
        (
            "SELECT * FROM cv, cu FOR UPDATE OF cv",
            "UPDATE cu SET z = 1 WHERE CURRENT OF c",
            "does not have a FOR UPDATE/SHARE reference to table \"cu\"",
        ),
        (
            "SELECT * FROM (SELECT * FROM ct) s, cu FOR UPDATE OF s",
            "UPDATE cu SET z = 1 WHERE CURRENT OF c",
            "does not have a FOR UPDATE/SHARE reference to table \"cu\"",
        ),
        (
            "SELECT * FROM (VALUES (1)) v(x)",
            "UPDATE ct SET b = 'v' WHERE CURRENT OF c",
            "is not a simply updatable scan of table \"ct\"",
        ),
    ] {
        ok(&mut s, "BEGIN");
        ok(&mut s, &format!("DECLARE c CURSOR FOR {query}"));
        ok(&mut s, "FETCH c");
        let (code, msg, _) = refused(&mut s, write);
        assert_eq!(code, "24000");
        assert!(msg.contains(refusal), "{query}: {msg}");
        ok(&mut s, "ROLLBACK");
    }
    ok(&mut s, "BEGIN");
    ok(
        &mut s,
        "DECLARE c CURSOR FOR SELECT a FROM (SELECT a, count(*) FROM ct GROUP BY a) s",
    );
    ok(&mut s, "FETCH c");
    let (code, msg, _) = refused(&mut s, "DELETE FROM ct WHERE CURRENT OF c");
    assert_eq!(code, "24000");
    assert!(msg.contains("not a simply updatable scan"), "{msg}");
    ok(&mut s, "ROLLBACK");
    // a derived table's rows locked, read by the system columns it names
    ok(&mut s, "BEGIN");
    let sql = "SELECT a, ctid FROM (SELECT a, ct.ctid, ct.tableoid > 0 FROM ct) s FOR UPDATE";
    assert_eq!(ok(&mut s, sql).join("|"), "1|(0,1)|2|(0,2)|3|(0,3)");
    ok(&mut s, "ROLLBACK");
    assert_eq!(
        one(&mut s, "SELECT string_agg(b, ',' ORDER BY a) FROM ct"),
        "x,y,z"
    );
}

#[test]
fn explain_reads_the_one_row() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "CREATE TABLE ct (a int PRIMARY KEY, b text)",
        "INSERT INTO ct VALUES (1, 'x')",
        "BEGIN",
        "DECLARE c CURSOR FOR SELECT * FROM ct",
        "FETCH c",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "EXPLAIN (COSTS OFF) DELETE FROM ct WHERE CURRENT OF c",
            "Delete on ct|  ->  Tid Scan on ct|        TID Cond: CURRENT OF c",
        ),
        (
            "EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, SUMMARY OFF, BUFFERS OFF) \
             UPDATE ct SET b = 'q' WHERE CURRENT OF c",
            "Update on ct (actual rows=0.00 loops=1)|  ->  Tid Scan on ct (actual rows=1.00 loops=1)|        TID Cond: CURRENT OF c",
        ),
    ] {
        assert_eq!(ok(&mut s, sql).join("|"), want, "{sql}");
    }
    assert_eq!(one(&mut s, "SELECT b FROM ct"), "q");
}
