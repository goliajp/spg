//! 9.2.0 — a LANGUAGE sql function whose body writes runs as PostgreSQL
//! 18.6 runs it: each statement in turn, the first row the last one
//! answers its value (`insert into log values (x) returning x`). SPG
//! refused any body but a SELECT, 9.1.0 alike, and a body selecting
//! `lo_create(x)` found no such function. And a PL/pgSQL `insert … returning
//! x into r` reads its parameter x, where SPG left x unbound.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_sql_function_body_may_write() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table log (v int)",
        "create function ins(x int) returns int language sql as \
         'insert into log values (x) returning x'",
        "create function ins2(x int) returns int language sql as 'insert into log values ($1); \
         insert into log values ($1 * 10); select count(*)::int from log'",
        "create function insv(x int) returns void language sql as 'insert into log values (x)'",
        "create function upd(x int) returns bigint language sql as \
         'update log set v = v + x returning v'",
        "create function lo(x oid) returns oid language sql as 'select lo_create(x)'",
        "create function p1(x int) returns int language plpgsql as \
         'declare r int; begin insert into log values (x) returning x into r; return r; end'",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("select ins(5)", &["5"][..]),
        ("select ins2(7)", &["3"]),
        ("select insv(9)", &[""]),
        ("select v from log order by v", &["5", "7", "9", "70"]),
        (
            "select ins(v) from (values (100), (200)) s(v) order by 1",
            &["100", "200"],
        ),
        ("select upd(1)", &["6"]),
        ("select count(*), sum(v) from log", &["6|397"]),
        ("select lo(7105)", &["7105"]),
        (
            "select count(*) from pg_largeobject_metadata where oid = 7105",
            &["1"],
        ),
        ("select p1(3)", &["3"]),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
}
