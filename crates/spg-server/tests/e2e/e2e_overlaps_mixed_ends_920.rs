//! 9.2.0 — OVERLAPS with an interval end or ends of two types, and the
//! three built-ins 9.1.0 answered differently beside it: `array_fill` of a
//! typed NULL and `AT TIME ZONE` over time, date and timetz. 9.1.0 answered
//! `f` for the first two. Expected values are PostgreSQL 18.6's, in a UTC
//! session.

use crate::common::ChildGuard;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn overlaps_and_its_neighbours_answer_as_postgresql_does() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    let mut wrong = Vec::new();
    for (sql, want) in [
        (
            "SELECT (timestamp '2020-01-01', interval '10 days') OVERLAPS \
             (timestamp '2020-01-05', timestamp '2020-01-06')",
            "t",
        ),
        (
            "SELECT (date '2020-01-01', interval '10 days') OVERLAPS \
             (date '2020-01-05', date '2020-01-06')",
            "t",
        ),
        (
            "SELECT (date '2020-01-01', timestamp '2020-01-02 12:00') OVERLAPS \
             (timestamp '2020-01-02', timestamp '2020-01-03')",
            "t",
        ),
        (
            "SELECT array_fill(NULL::int, ARRAY[2])::text",
            "{NULL,NULL}",
        ),
        (
            "SELECT pg_typeof(array_fill(NULL::int, ARRAY[2]))",
            "integer[]",
        ),
        (
            "SELECT (time '10:00' AT TIME ZONE 'UTC')::text",
            "10:00:00+00",
        ),
        (
            "SELECT (date '2020-01-01' AT TIME ZONE 'UTC')::text",
            "2020-01-01 00:00:00",
        ),
        (
            "SELECT (timetz '10:00+02' AT TIME ZONE 'UTC')::text",
            "08:00:00+00",
        ),
    ] {
        let got = one(&mut s, sql);
        if got != want {
            wrong.push(format!("{sql}: {got}, want {want}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
