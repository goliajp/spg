//! 9.2.0 — xid has no ordering and oid no sum or avg, wherever the values
//! come from: over a VALUES list SPG once answered `count(distinct x)`,
//! `array_agg(x ORDER BY x)`, `sum(o)` and `avg(o)` that it refused over a
//! table's column. Expected answers are PostgreSQL 18.6's.

use crate::common::ChildGuard;
use crate::e2e_error_position_900::{at, open, refused, run};
use crate::e2e_table_locks_920::{spawn, unique_dir};

#[test]
fn xid_and_oid_aggregates_are_refused_over_values_and_columns() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _child = ChildGuard(child);
    let mut s = open(&addr);
    run(&mut s, "CREATE TABLE g1_x (x xid, o oid)");
    let ordering = "could not identify an ordering operator for type xid";
    for (sql, message, place) in [
        (
            "SELECT count(DISTINCT x) FROM (VALUES ('1'::xid), ('2'::xid)) v(x)",
            ordering,
            "x)",
        ),
        (
            "SELECT array_agg(x ORDER BY x) FROM (VALUES ('2'::xid), ('1'::xid)) v(x)",
            ordering,
            "x) FROM",
        ),
        (
            "SELECT sum(x) FROM (VALUES (1::oid)) v(x)",
            "function sum(oid) does not exist",
            "sum",
        ),
        (
            "SELECT avg(x) FROM (VALUES (1::oid)) v(x)",
            "function avg(oid) does not exist",
            "avg",
        ),
        ("SELECT count(DISTINCT x) FROM g1_x", ordering, "x)"),
        (
            "SELECT array_agg(x ORDER BY x) FROM g1_x",
            ordering,
            "x) FROM",
        ),
        (
            "SELECT sum(o) FROM g1_x",
            "function sum(oid) does not exist",
            "sum",
        ),
        (
            "SELECT avg(o) FROM g1_x",
            "function avg(oid) does not exist",
            "avg",
        ),
    ] {
        assert_eq!(
            refused(&mut s, sql),
            (
                String::from("42883"),
                String::from(message),
                Some(at(sql, place))
            ),
            "{sql}"
        );
    }
}
