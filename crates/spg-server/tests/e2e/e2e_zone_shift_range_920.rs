//! 9.2.0 — a wall clock read in a session zone, checked against the timestamp range.
//!
//! Turning a wall clock into an instant subtracted the zone's offset unchecked: in
//! `America/New_York`, `'294247-01-10 00:00'::timestamptz` (five hours past SPG's last instant)
//! panicked a debug build and wrapped in a release one, and a date, a timestamp, `AT TIME ZONE`
//! and `make_timestamptz` did the same. The range's first instant was checked on the wall clock,
//! not on the instant: Tokyo took `'4714-11-24 00:00 BC'`, before 4714-11-24 00:00 UTC BC, and
//! New York refused `'4714-11-23 23:00 BC'`, after it. A wall clock past an i64 was refused
//! though its instant is in range. PostgreSQL 18.6's own range runs on to 294276, so near SPG's
//! last instant it answers where SPG refuses with 22008.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{at, refused};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn literal_out_of_range(sql: &str, literal: &str) -> (String, String, Option<String>) {
    (
        "22008".into(),
        format!("timestamp out of range: \"{literal}\""),
        Some(at(sql, &format!("'{literal}'"))),
    )
}

fn plain(code: &str, msg: &str) -> (String, String, Option<String>) {
    (code.into(), msg.into(), None)
}

#[test]
fn a_shift_past_the_last_instant_is_refused_not_a_panic() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "SET TIME ZONE 'America/New_York'");
    for literal in ["294247-01-10 00:00", "294247-01-09 23:00:54.775807"] {
        let sql = format!("SELECT '{literal}'::timestamptz");
        assert_eq!(refused(&mut s, &sql), literal_out_of_range(&sql, literal));
    }
    for sql in [
        "SELECT '294247-01-10 00:00'::timestamp::timestamptz",
        "SELECT timestamp '294247-01-10 00:00' AT TIME ZONE 'America/New_York'",
        "SELECT make_timestamptz(294247, 1, 10, 0, 0, 0)",
        "SELECT make_timestamptz(294247, 1, 10, 0, 0, 0, 'America/New_York')",
    ] {
        assert_eq!(
            refused(&mut s, sql),
            plain("22008", "timestamp out of range"),
            "{sql}"
        );
    }
    for sql in [
        "SELECT '294247-01-10'::date::timestamptz",
        "SELECT '294247-01-11'::date::timestamptz",
    ] {
        assert_eq!(
            refused(&mut s, sql),
            plain("22008", "date out of range for timestamp"),
            "{sql}"
        );
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT '294247-01-09 23:00:54.775806'::timestamptz, \
             timestamp '294247-01-10 00:00' AT TIME ZONE 'Asia/Tokyo'"
        ),
        "294247-01-09 23:00:54.775806-05|294247-01-09 10:00:00-05"
    );
}

#[test]
fn the_first_instant_bounds_the_instant_not_the_wall_clock() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "SET TIME ZONE 'America/New_York'");
    assert_eq!(
        one(
            &mut s,
            "SELECT '4714-11-23 23:00 BC'::timestamptz, '4714-11-23 19:03:58 BC'::timestamptz, \
             '4714-11-24 05:00+00 BC'::timestamptz"
        ),
        "4714-11-23 23:00:00-04:56:02 BC|4714-11-23 19:03:58-04:56:02 BC|\
         4714-11-24 00:03:58-04:56:02 BC"
    );
    for literal in ["4714-11-23 19:03:57 BC", "4714-11-22 23:00 BC"] {
        let sql = format!("SELECT '{literal}'::timestamptz");
        assert_eq!(refused(&mut s, &sql), literal_out_of_range(&sql, literal));
    }
    ok(&mut s, "SET TIME ZONE 'Asia/Tokyo'");
    for literal in [
        "4714-11-24 00:00 BC",
        "4714-11-24 00:00+09 BC",
        "4714-11-24 00:00 BC Asia/Tokyo",
    ] {
        let sql = format!("SELECT '{literal}'::timestamptz");
        assert_eq!(refused(&mut s, &sql), literal_out_of_range(&sql, literal));
    }
    for (sql, msg) in [
        (
            "SELECT '4714-11-24 BC'::date::timestamptz",
            "date out of range for timestamp",
        ),
        (
            "SELECT '4714-11-24 00:00 BC'::timestamp::timestamptz",
            "timestamp out of range",
        ),
        (
            "SELECT timestamp '4714-11-24 00:00 BC' AT TIME ZONE 'Asia/Tokyo'",
            "timestamp out of range",
        ),
        (
            "SELECT timestamp '4714-11-24 00:00 BC' AT TIME ZONE 'UTC-3'",
            "timestamp out of range",
        ),
        (
            "SELECT make_timestamptz(-4714, 11, 24, 0, 0, 0)",
            "timestamp out of range",
        ),
    ] {
        assert_eq!(refused(&mut s, sql), plain("22008", msg), "{sql}");
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT '4714-11-24 09:18:59 BC'::timestamptz, '4714-11-25 BC'::date::timestamptz, \
             make_timestamptz(-4714, 11, 24, 9, 18, 59)"
        ),
        "4714-11-24 09:18:59+09:18:59 BC|4714-11-25 00:00:00+09:18:59 BC|\
         4714-11-24 09:18:59+09:18:59 BC"
    );
}

#[test]
fn a_wall_clock_past_an_i64_names_an_instant_in_range() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "SET TIME ZONE 'Asia/Tokyo'");
    assert_eq!(
        one(
            &mut s,
            "SELECT '294247-01-10 13:00:54.775806'::timestamptz, \
             '294247-01-10 04:00:54.775806+00'::timestamptz, \
             '294247-01-10 04:00:54.775806+00'::timestamptz::date, \
             '294247-01-10 04:00:54.775806+00'::timestamptz::time"
        ),
        "294247-01-10 13:00:54.775806+09|294247-01-10 13:00:54.775806+09|\
         294247-01-10|13:00:54.775806"
    );
    let sql = "SELECT '294247-01-10 13:00:54.775807'::timestamptz";
    assert_eq!(
        refused(&mut s, sql),
        literal_out_of_range(sql, "294247-01-10 13:00:54.775807")
    );
}

#[test]
fn a_negative_year_counts_back_from_one_bc() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "SET TIME ZONE 'America/New_York'");
    assert_eq!(
        one(
            &mut s,
            "SELECT make_timestamp(-1, 1, 1, 0, 0, 0), make_timestamp(-5, 2, 29, 0, 0, 0), \
             make_timestamp(-4714, 11, 24, 0, 0, 0), make_timestamptz(-1, 1, 1, 0, 0, 0, 'UTC')"
        ),
        "0001-01-01 00:00:00 BC|0005-02-29 00:00:00 BC|4714-11-24 00:00:00 BC|\
         0002-12-31 19:03:58-04:56:02 BC"
    );
    for (sql, msg) in [
        (
            "SELECT make_timestamp(-4, 2, 29, 0, 0, 0)",
            "date field value out of range: -4-02-29",
        ),
        (
            "SELECT make_timestamp(0, 1, 1, 0, 0, 0)",
            "date field value out of range: 0-01-01",
        ),
        (
            "SELECT make_timestamp(-4714, 11, 23, 0, 0, 0)",
            "timestamp out of range: -4714-11-23 0:00:00",
        ),
        (
            "SELECT make_timestamptz(-4714, 11, 23, 20, 0, 0)",
            "timestamp out of range: -4714-11-23 20:00:00",
        ),
        (
            "SELECT make_timestamp(294277, 1, 1, 5, 7, 8.5)",
            "timestamp out of range: 294277-01-01 5:07:8.5",
        ),
    ] {
        assert_eq!(refused(&mut s, sql), plain("22008", msg), "{sql}");
    }
}

#[test]
fn a_made_timestamp_names_its_seconds_as_c_g_prints_them() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let end = "make_timestamp(294277, 1, 1, 5, 7, ";
    for (secs, shown) in [
        ("9.999999", "10"),
        ("12.00004", "12"),
        ("0.000001", "1e-06"),
        ("59.9999999", "60"),
        ("0.00000015", "1.5e-07"),
        ("7.25", "7.25"),
        ("0", "00"),
        ("1.234567", "1.23457"),
        ("59.999995", "60"),
        ("0.0001", "0.0001"),
        ("0.00001", "1e-05"),
        ("1.0000005", "01"),
        ("5.000001", "05"),
        ("0.123456789", "0.123457"),
        ("45.678901", "45.6789"),
    ] {
        let sql = format!("SELECT {end}{secs})");
        let msg = format!("timestamp out of range: 294277-01-01 5:07:{shown}");
        assert_eq!(refused(&mut s, &sql), plain("22008", &msg), "{sql}");
    }
    for (sql, msg) in [
        (
            "SELECT make_timestamptz(294277, 1, 1, 5, 7, 0.000001, 'UTC')",
            "timestamp out of range: 294277-01-01 5:07:1e-06",
        ),
        (
            "SELECT make_timestamp(-4714, 11, 23, 0, 0, 9.9999999)",
            "timestamp out of range: -4714-11-23 0:00:10",
        ),
        (
            "SELECT make_timestamp(2024, 1, 1, 25, 0, 0)",
            "time field value out of range: 25:00:00",
        ),
        (
            "SELECT make_timestamp(2024, 1, 1, 0, 60, 0)",
            "time field value out of range: 0:60:00",
        ),
        (
            "SELECT make_timestamp(2024, 1, 1, 0, 0, -0.000001)",
            "time field value out of range: 0:00:-1e-06",
        ),
        (
            "SELECT make_timestamp(2024, 1, 1, 0, 0, 123456789.5)",
            "time field value out of range: 0:00:1.23457e+08",
        ),
        (
            "SELECT make_timestamp(294277, 1, 1, 5, 7, 99.5)",
            "time field value out of range: 5:07:99.5",
        ),
        (
            "SELECT make_timestamptz(2024, 1, 1, 3, 7, 61.5, 'UTC')",
            "time field value out of range: 3:07:61.5",
        ),
    ] {
        assert_eq!(refused(&mut s, sql), plain("22008", msg), "{sql}");
    }
    // the hour 24 and the 60th second are the next day's or minute's start, and a fraction
    // past the microsecond rounds
    assert_eq!(
        one(
            &mut s,
            "SELECT make_timestamp(2024, 1, 1, 24, 0, 0), make_timestamp(2024, 1, 1, 0, 0, 60), \
             make_timestamp(2024, 1, 1, 0, 0, 59.9999999), \
             make_timestamp(2024, 1, 1, 0, 0, 1.0000005)"
        ),
        "2024-01-02 00:00:00|2024-01-01 00:01:00|2024-01-01 00:01:00|2024-01-01 00:00:01.000001"
    );
}
