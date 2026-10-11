//! 9.2.0 — `nextval`, `currval` and `setval` inside a function body, as
//! PostgreSQL 18.6 runs them: `r := nextval('sq')` in PL/pgSQL, `SELECT
//! nextval('sq')` as a SQL body, once per row when a FROM calls it, and in
//! a DO block. They said `nextval() requires a sequence resolver
//! (read-only context)`. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_from_item_describe_wire_v7410::describe_and_run;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_function_body_moves_a_sequence() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SEQUENCE sq",
        "CREATE FUNCTION nx() RETURNS bigint LANGUAGE plpgsql AS $$ \
         DECLARE r bigint; BEGIN r := nextval('sq'); RETURN r; END $$",
        "CREATE FUNCTION cv() RETURNS bigint LANGUAGE plpgsql AS $$ \
         BEGIN RETURN currval('sq'); END $$",
        "CREATE FUNCTION sv(n bigint) RETURNS bigint LANGUAGE plpgsql AS $$ \
         BEGIN RETURN setval('sq', n); END $$",
        "CREATE FUNCTION snx() RETURNS bigint LANGUAGE sql AS $$ SELECT nextval('sq') $$",
        "CREATE TABLE t (a int)",
        "INSERT INTO t VALUES (1), (2), (3)",
        "CREATE FUNCTION wn() RETURNS bigint LANGUAGE plpgsql AS $$ \
         DECLARE r bigint; BEGIN r := nextval('sq'); INSERT INTO t VALUES (r); RETURN r; END $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT nx()", "1"),
        ("SELECT nx()", "2"),
        ("SELECT a, nx() FROM t ORDER BY a", "1|3,2|4,3|5"),
        ("SELECT currval('sq')", "5"),
        ("SELECT cv()", "5"),
        ("SELECT snx()", "6"),
        ("SELECT a, snx() FROM t WHERE a < 3 ORDER BY a", "1|7,2|8"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "BEGIN");
    assert_eq!(one(&mut s, "SELECT nx()"), "9");
    ok(&mut s, "ROLLBACK");
    // a value handed out is not handed back by a rollback
    assert_eq!(one(&mut s, "SELECT nextval('sq')"), "10");
    ok(
        &mut s,
        "DO $$ DECLARE r bigint; BEGIN r := nextval('sq'); END $$",
    );
    assert_eq!(one(&mut s, "SELECT nextval('sq')"), "12");
    assert_eq!(one(&mut s, "SELECT sv(100)"), "100");
    assert_eq!(one(&mut s, "SELECT nextval('sq')"), "101");
    assert_eq!(one(&mut s, "SELECT wn()"), "102");
    assert_eq!(one(&mut s, "SELECT max(a) FROM t"), "102");
    // over the extended protocol too, which streams a read
    let got = describe_and_run(&mut s, "SELECT nx() FROM t WHERE a < $1", &["3"]);
    assert_eq!(got.rows, ["103", "104"]);
    child.kill().unwrap();
    child.wait().unwrap();
}
