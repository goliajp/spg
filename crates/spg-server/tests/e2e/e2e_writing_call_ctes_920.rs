//! A call that writes, in a SELECT with no FROM, whose argument or WHERE
//! reads a WITH query: PostgreSQL 18.6 runs it with the WITH query in
//! sight (`with c as (select 10 as k) select w((select k from c))` writes
//! 10 and answers 10). SPG refused it, 9.1.0 alike: "function w writes
//! (INSERT / UPDATE / DELETE), which is supported only when a SELECT with
//! no FROM calls it". Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_writing_call_reads_the_statements_with_queries() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table log (x int)",
        "create table src (k int)",
        "insert into src values (3), (4)",
        "create function w(x int) returns int language plpgsql as \
         $$ begin insert into log values (x); return x; end $$",
        "create function ws(x text) returns text language plpgsql as \
         $$ begin insert into log values (length(x)); return x; end $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "with c as (select 10 as k) select w((select k from c))",
            "10",
        ),
        (
            "with c as (select k from src) \
             select w((select max(k) from c)) as m, w((select count(*)::int from c)) as n",
            "4|2",
        ),
        (
            "with c as (select 5 as k) select w(1) where exists (select 1 from c)",
            "1",
        ),
        (
            "with c as (select 5 as k) \
             select w(2) where not exists (select 1 from c where k > 9)",
            "2",
        ),
        (
            "with c as (select 'abcdef'::text as s) select ws((select s from c))",
            "abcdef",
        ),
        (
            "with recursive r(n) as (select 1 union all select n + 1 from r where n < 4) \
             select w((select sum(n)::int from r))",
            "10",
        ),
        (
            "with c as (select 6 as k) select w((select k from c)) + (select k from c) as both",
            "12",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    // a WHERE that does not hold runs no call
    let none = "with c as (select 5 as k) select w(99) where exists (select 1 from c where k > 9)";
    assert!(ok(&mut s, none).is_empty(), "{none}");
    // a WITH query that itself writes runs once, apart from the call
    let own = "with c as (select w(5) as k) select w((select k from c) + 1)";
    assert_eq!(ok(&mut s, own), ["6"], "{own}");
    assert_eq!(
        ok(
            &mut s,
            "select string_agg(x::text, ',' order by x) from log"
        ),
        ["1,2,2,4,5,6,6,6,10,10"]
    );
}
