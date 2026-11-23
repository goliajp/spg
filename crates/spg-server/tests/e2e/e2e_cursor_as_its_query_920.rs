//! 9.2.0 — a cursor answers what its query answers. One over a single
//! table read that table's rows past the executor: without the SELECT
//! privilege or the policies of its row security, none of a partitioned
//! table's rows or of an inheritance child's, without the locks of a FOR
//! UPDATE, and with no check of the names and types it used. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_cursor_answers_what_its_query_answers() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "CREATE TABLE lp (k int, v int) PARTITION BY LIST (k)",
        "CREATE TABLE lp1 PARTITION OF lp FOR VALUES IN (1)",
        "INSERT INTO lp VALUES (1, 5)",
        "CREATE TABLE li (a int)",
        "CREATE TABLE lic () INHERITS (li)",
        "INSERT INTO li VALUES (1)",
        "INSERT INTO lic VALUES (2)",
        "CREATE TABLE lr (a int)",
        "INSERT INTO lr VALUES (1), (2)",
        "ALTER TABLE lr ENABLE ROW LEVEL SECURITY",
        "CREATE POLICY p ON lr USING (a = 1)",
        "CREATE TABLE lq (a int)",
        "INSERT INTO lq VALUES (1)",
        "CREATE ROLE lzr",
        "GRANT SELECT ON lr TO lzr",
        "CREATE FUNCTION lzf(int) RETURNS int LANGUAGE sql AS 'SELECT $1 + 1'",
    ] {
        ok(&mut s, sql);
    }
    for (query, want) in [
        ("SELECT v FROM lp", "5"),
        ("SELECT * FROM li", "1,2"),
        ("SELECT * FROM ONLY li", "1"),
        ("SELECT generate_series(1, a) FROM lic", "1,2"),
        ("SELECT row_number() OVER () FROM li", "1,2"),
        ("SELECT ctid FROM lq", "(0,1)"),
        ("SELECT lq FROM lq", "(1)"),
        ("SELECT a FROM lq WHERE now() IS NOT NULL", "1"),
        ("SELECT lzf(a) FROM lq WHERE a = 1", "2"),
        ("SELECT a FROM li WHERE a > 1", "2"),
    ] {
        ok(&mut s, "BEGIN");
        ok(&mut s, &format!("DECLARE c CURSOR FOR {query}"));
        assert_eq!(one(&mut s, "FETCH ALL FROM c"), want, "{query}");
        ok(&mut s, "ROLLBACK");
    }
    for (query, message) in [
        ("SELECT nosuch FROM lq", "column \"nosuch\" does not exist"),
        (
            "SELECT a FROM lq WHERE nosuch = 1",
            "column \"nosuch\" does not exist",
        ),
        (
            "SELECT a FROM lq WHERE a = 'x'",
            "invalid input syntax for type integer: \"x\"",
        ),
        (
            "SELECT a FROM lq WHERE a",
            "argument of WHERE must be type boolean, not type integer",
        ),
        (
            "SELECT nosuch(a) FROM lq",
            "function nosuch(integer) does not exist",
        ),
        (
            "SELECT a FROM lq FOR UPDATE OF nosuch",
            "relation \"nosuch\" in FOR UPDATE clause not found in FROM clause",
        ),
    ] {
        ok(&mut s, "BEGIN");
        let e = err(&mut s, &format!("DECLARE c CURSOR FOR {query}"));
        assert!(e.contains(message), "{query}: {e}");
        ok(&mut s, "ROLLBACK");
    }
    ok(&mut s, "BEGIN");
    ok(&mut s, "SET LOCAL ROLE lzr");
    ok(&mut s, "DECLARE c CURSOR FOR SELECT * FROM lr");
    assert_eq!(one(&mut s, "FETCH ALL FROM c"), "1");
    let e = err(&mut s, "DECLARE d CURSOR FOR SELECT * FROM lq");
    assert!(e.contains("permission denied for table lq"), "{e}");
    ok(&mut s, "ROLLBACK");
    // the rows a FOR UPDATE cursor fetched are locked
    ok(&mut s, "BEGIN");
    ok(&mut s, "DECLARE c CURSOR FOR SELECT a FROM lq FOR UPDATE");
    assert_eq!(one(&mut s, "FETCH c"), "1");
    let mut other = reconnect(&dir);
    ok(&mut other, "SET lock_timeout = '300ms'");
    let e = err(&mut other, "UPDATE lq SET a = 2");
    assert!(e.contains("lock timeout"), "{e}");
    ok(&mut s, "COMMIT");
    ok(&mut other, "UPDATE lq SET a = 2");
}
