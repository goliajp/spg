//! A SELECT with a data-modifying WITH query that calls a function that
//! writes: PostgreSQL 18.6 runs both (`with c as (insert … returning k)
//! select w((select k from c))` inserts into both tables and answers 9).
//! SPG refused it, "function w writes (INSERT / UPDATE / DELETE), which is
//! supported only when a SELECT with no FROM calls it". Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_writing_call_runs_after_a_writing_with_query() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let guard = crate::common::ChildGuard(child);
    for sql in [
        "create table log (x int)",
        "create table src (k int)",
        "create function w(x int) returns int language plpgsql as \
         $$ begin insert into log values (x); return x; end $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "with c as (insert into src values (9) returning k) select w((select k from c))",
            &["9"][..],
        ),
        (
            "with c as (insert into src values (3), (4) returning k) \
             select k, w(k * 10) from c order by k",
            &["3|30", "4|40"],
        ),
        (
            "with c as (delete from src where k = 3 returning k) select w(1) from c",
            &["1"],
        ),
        (
            "with c as (insert into src values (5) returning k) \
             select w(2) where exists (select 1 from c)",
            &["2"],
        ),
        (
            "with c as (insert into src values (6) returning k) select w(7)",
            &["7"],
        ),
        (
            "select string_agg(x::text, ',' order by x) from log",
            &["1,2,7,9,30,40"],
        ),
        (
            "select string_agg(k::text, ',' order by k) from src",
            &["4,5,6,9"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    // a crash: both tables' rows were logged
    drop(s);
    drop(guard);
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let both = "select (select string_agg(x::text, ',' order by x) from log), \
                (select string_agg(k::text, ',' order by k) from src)";
    assert_eq!(ok(&mut s, both), ["1,2,7,9,30,40|4,5,6,9"], "after a crash");
}
