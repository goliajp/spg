//! 9.2.0 — a call that writes in a branch of a set operation, or in a WITH
//! query, runs as PostgreSQL 18.6 runs it: each WITH query first, then each
//! branch in turn, a large object's creation too. SPG skipped a statement
//! with a UNION or a WITH entirely, so `lo_create` was a function that did
//! not exist (9.1.0 alike) and a writing function was refused.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_call_that_writes_runs_in_every_branch() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table log (x int)",
        "create function w(x int) returns int language plpgsql as \
         $$ begin insert into log values (x); return x; end $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select pg_typeof(lo_create(7105)) union all select pg_typeof(lo_create(7106))",
            &["oid", "oid"][..],
        ),
        (
            "select lo_create(7107) union all select lo_create(7108) order by 1",
            &["7107", "7108"],
        ),
        (
            "select count(*) from pg_largeobject_metadata where oid between 7105 and 7108",
            &["4"],
        ),
        ("select w(1) union all select w(2) order by 1", &["1", "2"]),
        ("with c as (select w(3)) select * from c", &["3"]),
        (
            "select w(v) from (values (4), (5)) s(v) union all select w(6) order by 1",
            &["4", "5", "6"],
        ),
        ("with c as (select 1 as k) select w(7)", &["7"]),
        (
            "with c as (select w(8) union all select w(9)) select * from c order by 1",
            &["8", "9"],
        ),
        ("select count(*) from log", &["9"]),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
}
