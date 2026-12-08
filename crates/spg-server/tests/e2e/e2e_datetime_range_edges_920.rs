//! 9.2.0 — the ends of the date and timestamp ranges.
//!
//! A date column given a timestamp's text read its day without the date
//! range, so `'4714-11-23 00:00 BC'` was stored where PostgreSQL 18.6
//! refuses it; `date out of range` carried 42883 and no position. A
//! timestamp is microseconds from 1970 in an i64 whose two extremes are
//! the infinities, so a finite input landing on one (`294247-01-10
//! 04:00:54.775807`, or `.7758066` rounded to it) answered `infinity`. SPG's
//! last timestamp is earlier than PostgreSQL's (294276-12-31), so past it
//! SPG refuses with `timestamp out of range` where PostgreSQL answers; it
//! never turns a finite input into an infinity.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{at, refused};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn out_of_range(ty: &str, sql: &str, literal: &str) -> (String, String, Option<String>) {
    (
        "22008".into(),
        format!("{ty} out of range: \"{literal}\""),
        Some(at(sql, &format!("'{literal}'"))),
    )
}

#[test]
fn a_date_read_from_a_timestamp_keeps_the_date_range() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE dr (d date)");
    for literal in [
        "4714-11-23 00:00 BC",
        "4714-11-23 23:59:59.9999995 BC",
        "5874898-01-01 00:00",
    ] {
        for sql in [
            format!("INSERT INTO dr VALUES ('{literal}')"),
            format!("SELECT '{literal}'::date"),
        ] {
            assert_eq!(
                refused(&mut s, &sql),
                out_of_range("date", &sql, literal),
                "{sql}"
            );
        }
    }
    ok(
        &mut s,
        "INSERT INTO dr VALUES ('4714-11-24 00:00 BC'), ('5874897-12-31 00:00')",
    );
    assert_eq!(
        one(&mut s, "SELECT string_agg(d::text, ',' ORDER BY d) FROM dr"),
        "4714-11-24 BC,5874897-12-31"
    );
}

#[test]
fn a_finite_timestamp_never_becomes_infinity() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "SET TIME ZONE 'UTC'");
    ok(&mut s, "CREATE TABLE tr (a timestamp, z timestamptz)");
    // the last microsecond before the i64 extreme, a tie rounded to even
    assert_eq!(
        one(
            &mut s,
            "SELECT '294247-01-10 04:00:54.775806'::timestamp, \
             '294247-01-10 04:00:54.7758065'::timestamp, \
             '294247-01-10 04:00:54.7758065+00'::timestamptz"
        ),
        "294247-01-10 04:00:54.775806|294247-01-10 04:00:54.775806|\
         294247-01-10 04:00:54.775806+00"
    );
    for (ty, literal) in [
        ("timestamp", "294247-01-10 04:00:54.7758066"),
        ("timestamp", "294247-01-10 04:00:54.775807"),
        ("timestamptz", "294247-01-10 04:00:54.775807+00"),
        ("timestamptz", "294247-01-10 04:00:54.7758066"),
    ] {
        let col = if ty == "timestamp" { "a" } else { "z" };
        for sql in [
            format!("SELECT '{literal}'::{ty}"),
            format!("SELECT {ty} '{literal}'"),
            format!("INSERT INTO tr ({col}) VALUES ('{literal}')"),
        ] {
            assert_eq!(
                refused(&mut s, &sql),
                out_of_range("timestamp", &sql, literal),
                "{sql}"
            );
        }
    }
    ok(
        &mut s,
        "INSERT INTO tr VALUES ('294247-01-10 04:00:54.7758065', '294247-01-10 04:00:54.775806')",
    );
    assert_eq!(
        one(&mut s, "SELECT a, z, isfinite(a), isfinite(z) FROM tr"),
        "294247-01-10 04:00:54.775806|294247-01-10 04:00:54.775806+00|t|t"
    );
}

#[test]
fn only_the_instant_of_a_zoned_timestamp_has_to_be_finite() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "SET TIME ZONE 'UTC'");
    // a wall clock on the i64 extreme, an hour east of UTC, is an hour before it
    assert_eq!(
        one(
            &mut s,
            "SELECT '294247-01-10 04:00:54.775807+01'::timestamptz, \
             date '294247-01-10' + timetz '04:00:54.775807+01'"
        ),
        "294247-01-10 03:00:54.775807+00|294247-01-10 03:00:54.775807+00"
    );
}

#[test]
fn arithmetic_landing_on_the_extreme_is_out_of_range() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "SET TIME ZONE 'UTC'");
    for sql in [
        "SELECT date '294247-01-10' + time '04:00:54.775807'",
        "SELECT time '04:00:54.775807' + date '294247-01-10'",
        "SELECT date '294247-01-10' + timetz '04:00:54.775807+00'",
        "SELECT timestamp '294247-01-10 04:00:54.775806' + interval '1 microsecond'",
        "SELECT timestamp '294247-01-10 00:00' + interval '4:00:54.775807'",
    ] {
        let (code, msg, _) = refused(&mut s, sql);
        assert_eq!(
            (code.as_str(), msg.as_str()),
            ("22008", "timestamp out of range"),
            "{sql}"
        );
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT date '294247-01-10' + time '04:00:54.775806', \
             timestamp '294247-01-10 04:00:54.775805' + interval '1 microsecond'"
        ),
        "294247-01-10 04:00:54.775806|294247-01-10 04:00:54.775806"
    );
}
