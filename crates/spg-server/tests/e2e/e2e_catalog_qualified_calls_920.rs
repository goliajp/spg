//! 9.2.0 — a call written with its schema that nothing answers is named as
//! written, the cursor on the schema, as PostgreSQL 18.6 names it: SPG read
//! `pg_catalog.` off the name and pointed past it. `pg_catalog.lo_get` is
//! the built-in whatever user function shares its name.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_qualified_call_nothing_answers_is_named_as_written() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE SCHEMA s");
    ok(&mut s, "create table t (x int)");
    ok(&mut s, "insert into t values (1), (2)");
    for (sql, code, msg, at) in [
        (
            "select pg_catalog.nosuchfn(1)",
            "42883",
            "function pg_catalog.nosuchfn(integer) does not exist",
            "pg_catalog",
        ),
        (
            "select s.nosuchfn(1, 'a')",
            "42883",
            "function s.nosuchfn(integer, unknown) does not exist",
            "s.",
        ),
        (
            "select 1 + pg_catalog.nosuchfn()",
            "42883",
            "function pg_catalog.nosuchfn() does not exist",
            "pg_catalog",
        ),
        (
            "select pg_catalog.lower(1, 2)",
            "42883",
            "function pg_catalog.lower(integer, integer) does not exist",
            "pg_catalog",
        ),
        (
            "select pg_catalog.nosuchfn(x) from (select 1 as x) t",
            "42883",
            "function pg_catalog.nosuchfn(integer) does not exist",
            "pg_catalog",
        ),
        (
            "select pg_catalog.lower(x, x) from (select 1 as x) t",
            "42883",
            "function pg_catalog.lower(integer, integer) does not exist",
            "pg_catalog",
        ),
        (
            "select x from (select 1 as x) t where pg_catalog.lower(x + 1, 2) = 'a'",
            "42883",
            "function pg_catalog.lower(integer, integer) does not exist",
            "pg_catalog",
        ),
        (
            "select x from t where pg_catalog.lower(coalesce(x, 0), 2) = 'a'",
            "42883",
            "function pg_catalog.lower(integer, integer) does not exist",
            "pg_catalog",
        ),
        (
            "select sum(x) from t having pg_catalog.lower(sum(x), 2) = 'a'",
            "42883",
            "function pg_catalog.lower(bigint, integer) does not exist",
            "pg_catalog",
        ),
        (
            "select nosuch.f(1)",
            "3F000",
            "schema \"nosuch\" does not exist",
            "nosuch",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
        let pos = (sql.find(at).unwrap() + 1).to_string();
        assert_eq!(field(&e.body, b'P'), Some(pos), "{sql}");
    }
    let sql = "select pg_catalog.length('abc'), pg_catalog.upper('a')";
    assert_eq!(one(&mut s, sql), "3|A");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_catalog_qualified_large_object_call_is_the_built_in() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    assert_eq!(one(&mut s, "select lo_from_bytea(5001, 'one')"), "5001");
    ok(
        &mut s,
        "create function lo_get(int) returns text language sql as 'select ''mine'''",
    );
    ok(&mut s, "create table d (lo oid)");
    ok(&mut s, "insert into d values (5001)");
    for sql in [
        "select pg_catalog.lo_get(5001)",
        "select pg_catalog.lo_get(lo) from d",
        "select pg_catalog.lo_get(lo::oid) from d",
        "with w as (select pg_catalog.lo_get(5001) as b) select b from w",
    ] {
        assert_eq!(one(&mut s, sql), "\\x6f6e65", "{sql}");
    }
    ok(&mut s, "create table b (v bytea)");
    ok(&mut s, "insert into b values (pg_catalog.lo_get(5001))");
    ok(&mut s, "update b set v = pg_catalog.lo_get(5001, 0, 1)");
    assert_eq!(one(&mut s, "select v from b"), "\\x6f");
    child.kill().unwrap();
    child.wait().unwrap();
}
