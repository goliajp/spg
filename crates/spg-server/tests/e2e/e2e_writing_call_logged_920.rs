//! A SELECT that calls a function that writes answers rows, and what the
//! function wrote has to reach the log as any write's does: SPG logged a
//! statement that answered rows only when its text named a call it knew
//! (`nextval(`, …), so `select w(100)` was acknowledged and its row gone
//! after a crash, outside a transaction or in one.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn what_a_called_function_wrote_survives_a_crash() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let guard = crate::common::ChildGuard(child);
    for sql in [
        "create table u (v int)",
        "create function w(x int) returns int language plpgsql as \
         $$ begin insert into u values (x); return x; end $$",
        "create function sf(n int) returns setof int language sql as \
         'insert into u select generate_series(1, n) returning v * 10'",
        "begin",
        "select w(300)",
        "select * from w(400) x",
        "commit",
        "begin",
        "select w(500)",
        "rollback",
        "select w(100)",
        "select * from w(200) x",
        "select * from sf(2)",
        "select sf(1)",
    ] {
        ok(&mut s, sql);
    }
    let all = "select string_agg(v::text, ',' order by v) from u";
    let want = ["1,1,2,100,200,300,400"];
    assert_eq!(ok(&mut s, all), want);
    drop(s);
    drop(guard);
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    assert_eq!(ok(&mut s, all), want, "after a crash");
}
