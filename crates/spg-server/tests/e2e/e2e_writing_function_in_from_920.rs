//! A function that writes, called in FROM: PostgreSQL 18.6 calls it once
//! and reads its result as a table (`select * from f() x` inserts a row and
//! answers 1). SPG refused it, "function f writes (INSERT / UPDATE /
//! DELETE), which is supported only when a SELECT with no FROM calls it";
//! 9.1.0 answered "function f() does not return a set". Expected values
//! are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_writing_function_in_from_runs_once() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table u (v int)",
        "create function f() returns int language sql as \
         'insert into u values (1) returning 1'",
        "create function g(x int) returns int language plpgsql as \
         $$ begin insert into u values (x); return x * 2; end $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("select * from f() x", &["1"][..]),
        ("select x from g(5) x", &["10"]),
        (
            "select * from g(6) as t(y), (values (1), (2)) v(z) order by z",
            &["12|1", "12|2"],
        ),
        ("select count(*), sum(v) from u", &["3|12"]),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
}
