//! 9.2.0 — an INSERT's VALUES call a PL/pgSQL function whose body is
//! more than one statement: `INSERT INTO t VALUES (two())` said `a
//! multi-statement plpgsql body needs the engine (this context has
//! none)`. Such cells are read now before the row loop, each call once,
//! a writing body's writes kept, as PostgreSQL 18.6 runs them. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn values_call_a_multi_statement_function() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int)",
        "CREATE TABLE log (id int)",
        "CREATE SEQUENCE sq",
        "CREATE FUNCTION two() RETURNS int LANGUAGE plpgsql AS $$ \
         DECLARE x int; BEGIN x := 2; RETURN x; END $$",
        "CREATE FUNCTION nb() RETURNS int LANGUAGE plpgsql AS $$ \
         BEGIN DECLARE x int := 5; BEGIN RETURN x; END; END $$",
        "CREATE FUNCTION nx() RETURNS bigint LANGUAGE plpgsql AS $$ \
         DECLARE r bigint; BEGIN r := nextval('sq'); RETURN r; END $$",
        "CREATE FUNCTION wl(n int) RETURNS int LANGUAGE plpgsql AS $$ \
         BEGIN INSERT INTO log VALUES (n); RETURN n * 2; END $$",
        "INSERT INTO t VALUES (two())",
        "INSERT INTO t VALUES (nb())",
        "INSERT INTO t VALUES (nx()), (nx() + 10)",
        "INSERT INTO t VALUES (wl(4))",
        "PREPARE ins(int) AS INSERT INTO t VALUES (two() + $1)",
        "EXECUTE ins(100)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT a FROM t ORDER BY a"), "1,2,5,8,12,102");
    assert_eq!(one(&mut s, "SELECT id FROM log"), "4");
    child.kill().unwrap();
    child.wait().unwrap();
}
