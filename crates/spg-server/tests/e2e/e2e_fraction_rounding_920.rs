//! 9.2.0 — a time of day written with more than six fractional digits is
//! rounded to the microsecond, ties to even, and the rounding can carry
//! into the next second, day or year. SPG truncated a timestamp's extra
//! digits, refused more than nine, and refused more than six in a time or
//! timetz. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const STORED: &str = "SELECT t, t6, t3, t0, z, z3 FROM fr ORDER BY k";

#[test]
fn extra_fractional_digits_round_to_the_microsecond() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(&mut s, "SET TIME ZONE 'UTC'");
    ok(
        &mut s,
        "CREATE TABLE fr (k int, t timestamp, t6 timestamp(6), t3 timestamp(3), \
         t0 timestamp(0), z timestamptz, z3 timestamptz(3))",
    );
    ok(
        &mut s,
        "INSERT INTO fr VALUES \
         (1, '2024-01-02 03:04:05.1234567', '2024-01-02 03:04:05.1234565', \
          '2024-01-02 03:04:05.1235', '2024-01-02 03:04:05.5', \
          '2024-01-02 03:04:05.9999995+00', '2024-01-02 03:04:05.9995+00'), \
         (2, '2024-01-02 03:04:05.1234575', '2024-12-31 23:59:59.9999999', \
          '2024-01-02 03:04:05.1225', '2024-01-02 03:04:04.5', \
          '1999-01-02 03:04:05.0000005+00', '2024-01-02 03:04:05.0005+00'), \
         (3, '1960-01-02 03:04:05.1234565', '1960-01-02 03:04:05.1234575', \
          '1960-01-02 03:04:05.1225', '1960-01-02 03:04:04.5', \
          '0099-01-02 03:04:05.0000005+00 BC', '1960-01-02 03:04:05.0005+00')",
    );
    let stored = [
        "2024-01-02 03:04:05.123457|2024-01-02 03:04:05.123456|2024-01-02 03:04:05.124|\
         2024-01-02 03:04:06|2024-01-02 03:04:06+00|2024-01-02 03:04:06+00",
        "2024-01-02 03:04:05.123458|2025-01-01 00:00:00|2024-01-02 03:04:05.123|\
         2024-01-02 03:04:05|1999-01-02 03:04:05+00|2024-01-02 03:04:05.001+00",
        "1960-01-02 03:04:05.123456|1960-01-02 03:04:05.123458|1960-01-02 03:04:05.122|\
         1960-01-02 03:04:04|0099-01-02 03:04:05+00 BC|1960-01-02 03:04:05+00",
    ]
    .join(",");
    assert_eq!(one(&mut s, STORED), stored);
    assert_eq!(
        one(
            &mut s,
            "SELECT '2024-01-02 03:04:05.1234567'::timestamp, \
             '2024-01-02 03:04:05.1234567'::timestamp(7), \
             '2024-01-02 03:04:05.1234567'::timestamp(3), \
             '2024-01-02 03:04:05.1234567+00'::timestamptz(7), \
             CAST('2024-01-02 03:04:05.1234567' AS timestamp(7))"
        ),
        "2024-01-02 03:04:05.123457|2024-01-02 03:04:05.123457|2024-01-02 03:04:05.123|\
         2024-01-02 03:04:05.123457+00|2024-01-02 03:04:05.123457"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT '2024-01-02 03:04:05.12345678901234'::timestamp, \
             '2024-01-02 03:04:05.99999999'::timestamp"
        ),
        "2024-01-02 03:04:05.123457|2024-01-02 03:04:06"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT '03:04:05.1234567'::time, '03:04:05.1234567+01'::timetz, \
             '23:59:59.9999999'::time, '01:02:03.1234567'::time(7)"
        ),
        "03:04:05.123457|03:04:05.123457+01|24:00:00|01:02:03.123457"
    );
    ok(
        &mut s,
        "CREATE TABLE ft (k int, a time, b timetz, c time(2))",
    );
    ok(
        &mut s,
        "INSERT INTO ft VALUES (1, '03:04:05.1234567', '03:04:05.1234567+01', \
         '03:04:05.1250001')",
    );
    let times = "03:04:05.123457|03:04:05.123457+01|03:04:05.13";
    assert_eq!(one(&mut s, "SELECT a, b, c FROM ft"), times);
    across_restarts(&dir, child, |s| {
        ok(s, "SET TIME ZONE 'UTC'");
        assert_eq!(one(s, STORED), stored);
        assert_eq!(one(s, "SELECT a, b, c FROM ft"), times);
    })
    .kill()
    .unwrap();
}

/// A point with no digits after it is a zero fraction; a fraction that
/// rounds onto the i64 extreme SPG keeps for `infinity` (one microsecond
/// past `294247-01-10 04:00:54.775806`, SPG's last timestamp) is
/// `timestamp out of range`, where PostgreSQL, whose range runs on to
/// 294276-12-31, answers; a tie below it rounds to even and stays. A
/// date read from a timestamp's text keeps its own day, whatever the
/// time and zone after it say.
#[test]
fn a_fraction_at_the_edges() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    assert_eq!(
        one(
            &mut s,
            "SELECT '12:00:00.'::time, '2020-01-01 12:00:00.'::timestamp, '12:00:00.+01'::timetz"
        ),
        "12:00:00|2020-01-01 12:00:00|12:00:00+01"
    );
    let past = "22008 timestamp out of range: \"294247-01-10 04:00:54.7758066\"";
    assert_eq!(
        err(&mut s, "SELECT '294247-01-10 04:00:54.7758066'::timestamp"),
        past
    );
    assert_eq!(
        err(&mut s, "SELECT timestamp '294247-01-10 04:00:54.7758066'"),
        past
    );
    assert_eq!(
        err(
            &mut s,
            "SELECT '294247-01-10 03:00:54.7758066-01'::timestamptz"
        ),
        "22008 timestamp out of range: \"294247-01-10 03:00:54.7758066-01\""
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT '294247-01-10 04:00:54.7758065'::timestamp, \
             '294247-01-10 03:00:54.7758065-01'::timestamptz AT TIME ZONE 'UTC'"
        ),
        "294247-01-10 04:00:54.775806|294247-01-10 04:00:54.775806"
    );
    ok(&mut s, "CREATE TABLE te (a timestamp, d date)");
    assert_eq!(
        err(
            &mut s,
            "INSERT INTO te (a) VALUES ('294247-01-10 04:00:54.7758066')"
        ),
        past
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT '2020-12-31 23:59:59.9999995'::date, \
             '2020-12-31 23:59:59.9999995+00'::date, date '2020-12-31 23:59:59.9999995', \
             '2020-01-01 23:00-05'::date, '294276-12-31 23:59:59.9999995'::date"
        ),
        "2020-12-31|2020-12-31|2020-12-31|2020-01-01|294276-12-31"
    );
    ok(
        &mut s,
        "INSERT INTO te (d) VALUES ('2020-12-31 23:59:59.9999995'), ('2020-01-01 23:00-05')",
    );
    assert_eq!(
        one(&mut s, "SELECT string_agg(d::text, ',' ORDER BY d) FROM te"),
        "2020-01-01,2020-12-31"
    );
    child.kill().unwrap();
}
