//! 9.2.0 — UPDATE's SET and WHERE, and DELETE's WHERE, call a PL/pgSQL
//! function of more than one statement once per row: `UPDATE t SET b =
//! dbl(a)` said `a multi-statement plpgsql body needs the engine (this
//! context has none)`. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn update_and_delete_call_a_multi_statement_function_per_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int, b int)",
        "INSERT INTO t VALUES (1, 1), (2, 2), (3, 3)",
        "CREATE FUNCTION two() RETURNS int LANGUAGE plpgsql AS $$ \
         DECLARE x int; BEGIN x := 2; RETURN x; END $$",
        "CREATE FUNCTION dbl(n int) RETURNS int LANGUAGE plpgsql AS $$ \
         DECLARE x int; BEGIN x := n * 2; RETURN x; END $$",
        "CREATE SEQUENCE sq",
        "CREATE FUNCTION nx() RETURNS bigint LANGUAGE plpgsql AS $$ \
         DECLARE r bigint; BEGIN r := nextval('sq'); RETURN r; END $$",
    ] {
        ok(&mut s, sql);
    }
    let all = "SELECT * FROM t ORDER BY a";
    ok(&mut s, "UPDATE t SET b = dbl(a) + two()");
    assert_eq!(one(&mut s, all), "1|4,2|6,3|8");
    ok(&mut s, "UPDATE t SET b = 0 WHERE dbl(a) > 4");
    assert_eq!(one(&mut s, all), "1|4,2|6,3|0");
    ok(&mut s, "DELETE FROM t WHERE dbl(a) = two()");
    assert_eq!(one(&mut s, all), "2|6,3|0");
    ok(&mut s, "UPDATE t SET b = nx()");
    assert_eq!(one(&mut s, all), "2|1,3|2");
    assert_eq!(
        one(&mut s, "UPDATE t SET b = b + 1 RETURNING a, dbl(b)"),
        "2|4,3|6"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
