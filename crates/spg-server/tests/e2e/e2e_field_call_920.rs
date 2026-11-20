//! A connection's cached SELECT reads `f(x)` as a call or as the column
//! `x.f` by the functions there are when it runs: after CREATE FUNCTION
//! the same text calls it, after DROP FUNCTION it reads the column again,
//! as on PostgreSQL 18.6.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_cached_select_follows_create_and_drop_function() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table fa (id int, pv text)",
        "insert into fa values (1, 'x')",
    ] {
        ok(&mut s, sql);
    }
    let q = "select pv(b) from fa b";
    assert_eq!(ok(&mut s, q), vec!["x"]);
    ok(
        &mut s,
        "create function pv(fa) returns text language sql as 'select ''fn'''",
    );
    assert_eq!(ok(&mut s, q), vec!["fn"]);
    ok(&mut s, "drop function pv(fa)");
    assert_eq!(ok(&mut s, q), vec!["x"]);
}
