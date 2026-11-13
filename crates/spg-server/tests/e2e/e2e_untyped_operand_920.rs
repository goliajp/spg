//! An untyped string beside a typed operand is read as the operand type of
//! the operator PostgreSQL 18.6 resolves, not as the other operand's type:
//! `tz + '1 hour'` adds an interval, `j -> 'a'` takes a text key, while
//! `tz - '1 hour'` meets `timestamptz - timestamptz` first and is refused.
//! SPG read every such string as the other operand's type, so
//! `tz + '1 hour'` failed with an input syntax error, on an empty table
//! too, and `'1 hour' + tz` lost its zone.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const VALUES: &[(&str, &str)] = &[
    ("tz + '1 hour'", "2020-01-01 11:00:00+00"),
    ("'1 hour' + tz", "2020-01-01 11:00:00+00"),
    ("ts + '1 hour'", "2020-01-01 11:00:00"),
    ("'1 day' + ts", "2020-01-02 10:00:00"),
    ("d - '2020-01-01'", "0"),
    ("n + '1'", "6"),
    ("n * '2'", "10"),
    ("nm + '1.5'", "3.0"),
    ("iv * '2'", "2 days"),
    ("iv + '1 hour'", "1 day 01:00:00"),
    ("j -> 'a'", "1"),
    ("j ->> 'a'", "1"),
    ("j @> '{\"a\":1}'", "t"),
    ("arr || '{2}'", "{1,2}"),
    ("arr @> '{1}'", "t"),
    ("t || 'y'", "xy"),
    ("f * '2'", "5"),
    ("tm + '01:00'", "11:00:00"),
    ("tz > '2020-01-01'", "t"),
    ("ts < '2021-01-01'", "t"),
    ("n = '5'", "t"),
    ("tz + '1 mon'", "2020-02-01 10:00:00+00"),
    ("tz - '2020-01-01'", "10:00:00"),
    ("ts - '2020-01-01 09:00'", "01:00:00"),
];

const ERRORS: &[(&str, &str)] = &[
    (
        "tz - '1 hour'",
        "22007 invalid input syntax for type timestamp with time zone: \"1 hour\"",
    ),
    (
        "ts - '1 hour'",
        "22007 invalid input syntax for type timestamp: \"1 hour\"",
    ),
    ("d - '1'", "22007 invalid input syntax for type date: \"1\""),
];

#[test]
fn an_untyped_operand_takes_the_type_its_operator_takes() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "set timezone = 'UTC'");
    ok(
        &mut s,
        "create table o (tz timestamptz, ts timestamp, d date, n int, nm numeric, iv interval, j jsonb, arr int[], t text, f float8, tm time)",
    );
    // refused or accepted before a row is read
    for (e, _) in VALUES {
        ok(&mut s, &format!("select {e} from o"));
    }
    for (e, want) in ERRORS {
        assert_eq!(err(&mut s, &format!("select {e} from o")), *want, "{e}");
    }
    ok(
        &mut s,
        "insert into o values ('2020-01-01 10:00+00', '2020-01-01 10:00', '2020-01-01', 5, 1.5, '1 day', '{\"a\":1}', '{1}', 'x', 2.5, '10:00')",
    );
    for (e, want) in VALUES {
        assert_eq!(one(&mut s, &format!("select {e} from o")), *want, "{e}");
    }
    for (e, want) in ERRORS {
        assert_eq!(err(&mut s, &format!("select {e} from o")), *want, "{e}");
    }
}

/// A cast string is a constant PostgreSQL evaluates before it reads a row,
/// so a bad one is refused on an empty table, inside a branch that never
/// runs too.
#[test]
fn a_cast_string_constant_is_refused_before_a_row_is_read() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table o (tz timestamptz, n int)");
    for (sql, want) in [
        (
            "select '1 hour'::timestamptz from o",
            "22007 invalid input syntax for type timestamp with time zone: \"1 hour\"",
        ),
        (
            "select tz > 'x' from o",
            "22007 invalid input syntax for type timestamp with time zone: \"x\"",
        ),
        (
            "select case when false then 'x'::int end from o",
            "22P02 invalid input syntax for type integer: \"x\"",
        ),
        (
            "select n from o where n = 'y'::int",
            "22P02 invalid input syntax for type integer: \"y\"",
        ),
        (
            "select coalesce(n, 'z'::int) from o",
            "22P02 invalid input syntax for type integer: \"z\"",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    for sql in [
        "select 'abcdef'::varchar(2) from o",
        "select 'now'::timestamptz > tz from o",
    ] {
        ok(&mut s, sql);
    }
}

/// An untyped interval added to a timestamptz steps its months and days in
/// the session zone, as a typed one does: across the spring change in New
/// York, a month later is the same wall-clock hour.
#[test]
fn an_untyped_interval_steps_in_the_session_zone() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "set timezone = 'America/New_York'");
    ok(&mut s, "create table z (tz timestamptz)");
    ok(&mut s, "insert into z values ('2020-03-01 12:00-05')");
    assert_eq!(
        one(
            &mut s,
            "select tz + '1 mon', tz + '1 day', '1 mon' + tz from z"
        ),
        "2020-04-01 12:00:00-04|2020-03-02 12:00:00-05|2020-04-01 12:00:00-04"
    );
}
