//! 9.2.0 — a PL/pgSQL function that writes only through a call it makes
//! (`return inner_w(x + 1)`, `r := inner_w(x + 2)`) writes all the same, as
//! PostgreSQL 18.6 runs it, a few calls deep and row by row too. SPG refused
//! it, 9.1.0 alike: "function inner_w writes (INSERT / UPDATE / DELETE),
//! which is supported only when a SELECT with no FROM calls it". Nested too
//! deep for the connection's stack, a call is refused as PostgreSQL refuses
//! it (54001, `stack depth limit exceeded`), where SPG aborted the server.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_call_that_writes_makes_its_caller_write() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table log (x int)",
        "create function inner_w(x int) returns int language plpgsql as \
         $$ begin insert into log values (x); return x; end $$",
        "create function outer_w(x int) returns int language plpgsql as \
         $$ begin return inner_w(x + 1); end $$",
        "create function outer_w2(x int) returns int language plpgsql as \
         $$ declare r int; begin r := inner_w(x + 2); return r; end $$",
        "create function mid_w(x int) returns int language plpgsql as \
         $$ begin return inner_w(x) * 2; end $$",
        "create function top_w(x int) returns int language plpgsql as \
         $$ declare r int; begin r := mid_w(x + 1); return r + 1; end $$",
        "create function mk(x int) returns oid language plpgsql as \
         $$ begin return lo_from_bytea(x, 'hello'); end $$",
        "create function outer_mk(x int) returns oid language plpgsql as \
         $$ begin return mk(x + 1000); end $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("select outer_w(10)", &["11"][..]),
        ("select outer_w2(10)", &["12"]),
        ("select top_w(1)", &["5"]),
        (
            "select mid_w(v) from (values (10), (20)) s(v) order by 1",
            &["20", "40"],
        ),
        (
            "select x from log order by x",
            &["2", "10", "11", "12", "20"],
        ),
        ("select outer_mk(8200)", &["9200"]),
        (
            "select count(*) from pg_largeobject_metadata where oid = 9200",
            &["1"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    ok(
        &mut s,
        "create function r2(n int) returns int language plpgsql as \
         $$ begin if n = 0 then return 0; end if; return r2(n - 1) + 1; end $$",
    );
    assert_eq!(
        err_detail(&mut s, "select r2(100000)").0,
        "54001 stack depth limit exceeded"
    );
    assert_eq!(ok(&mut s, "select r2(10)"), ["10"]);
}
