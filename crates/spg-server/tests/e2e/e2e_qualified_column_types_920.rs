//! 9.2.0 — a qualified column is typed as its own FROM item's column, as
//! on PostgreSQL 18.6. With `u(a int, v text)` beside `t(k int, v int)`,
//! SPG typed `x.v` over `from u, t x`, and an outer `t.v` read in a
//! subquery over `u`, as `u.v`, and refused `x.v + a` with `operator does
//! not exist: text + integer` before reading a row.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};
use crate::e2e_user_type_wire_920::described;

#[test]
fn a_qualified_column_is_typed_as_its_own_items() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int, v int)");
    ok(&mut s, "create table u(a int, v text)");
    ok(&mut s, "insert into t values (1,10),(1,20),(2,30)");
    ok(&mut s, "insert into u values (10,'x')");
    for (sql, want) in [
        (
            "select (select t.v + a from u limit 1) + 1 from t order by 1",
            vec!["21", "31", "41"],
        ),
        (
            "select (select x.v + a from u, t x limit 1) from t order by 1",
            vec!["20", "20", "20"],
        ),
        (
            "select (select (o.v * 2) + a from u limit 1) from t o order by 1",
            vec!["30", "50", "70"],
        ),
        (
            "select k from t o where exists (select 1 from u where o.v + 1 = a + 1) order by 1",
            vec!["1"],
        ),
        (
            "select u.v || 'z', x.v + 1 from u, t x order by 2",
            vec!["xz|11", "xz|21", "xz|31"],
        ),
        (
            "select (select t.v || 'y' from u t limit 1) from t order by 1",
            vec!["xy", "xy", "xy"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    // an inner item of the same name shadows the outer one
    let (code, msg, _) = refused(&mut s, "select (select t.v + 1 from u t limit 1) from t");
    assert_eq!(
        (code.as_str(), msg.as_str()),
        ("42883", "operator does not exist: text + integer")
    );
}

#[test]
fn a_qualified_operand_of_a_user_type_is_its_own_items() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create type mood as enum ('a', 'b')");
    ok(&mut s, "create table u(a int, v mood)");
    ok(&mut s, "create table t(k int, v text)");
    // refused from the declared types, before any row: x.v is t's text
    let (code, msg, _) = refused(&mut s, "select x.v + 1 from u, t x");
    assert_eq!(
        (code.as_str(), msg.as_str()),
        ("42883", "operator does not exist: text + integer")
    );
    // a `*` lists the FROM items' columns and nothing else
    let oids = described(&mut s, "select * from u, t x where x.k = 1");
    assert_eq!(oids.len(), 4, "{oids:?}");
    assert_eq!((oids[0], oids[2], oids[3]), (23, 23, 25));
}
