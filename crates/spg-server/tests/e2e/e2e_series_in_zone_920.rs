//! 9.2.0 — a timestamptz `generate_series` is walked in the session zone,
//! as on PostgreSQL 18.6: a date bound is midnight on the session's clock,
//! a written timestamptz bound is read in the session zone, and a day or
//! month step keeps the wall-clock time across a daylight-saving edge.
//! SPG evaluated the bounds with no session, so outside UTC every
//! timestamptz series was shifted by the zone's offset, and a LATERAL
//! series over a timestamptz column came back as a zone-less timestamp.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_timestamptz_series_walks_the_session_zone() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "SET TimeZone = 'America/New_York'");
    for (sql, want) in [
        (
            "SELECT g FROM generate_series('2026-03-07'::date, '2026-03-09'::date, '1 day') g",
            &[
                "2026-03-07 00:00:00-05",
                "2026-03-08 00:00:00-05",
                "2026-03-09 00:00:00-04",
            ][..],
        ),
        (
            "SELECT g FROM generate_series('2026-03-07 12:00'::timestamptz, \
             '2026-03-09 12:00'::timestamptz, '1 day') g",
            &[
                "2026-03-07 12:00:00-05",
                "2026-03-08 12:00:00-04",
                "2026-03-09 12:00:00-04",
            ],
        ),
        (
            "SELECT g FROM generate_series('2026-03-08 00:00'::timestamptz, \
             '2026-03-08 04:00'::timestamptz, '1 hour') g",
            &[
                "2026-03-08 00:00:00-05",
                "2026-03-08 01:00:00-05",
                "2026-03-08 03:00:00-04",
                "2026-03-08 04:00:00-04",
            ],
        ),
        (
            "SELECT generate_series('2026-03-07'::date, '2026-03-08'::date, '1 day')",
            &["2026-03-07 00:00:00-05", "2026-03-08 00:00:00-05"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "SET TimeZone = 'Asia/Tokyo'");
    assert_eq!(
        ok(
            &mut s,
            "SELECT g FROM generate_series('2026-10-14'::timestamptz, '2026-10-15'::date, '12 hours') g"
        ),
        [
            "2026-10-14 00:00:00+09",
            "2026-10-14 12:00:00+09",
            "2026-10-15 00:00:00+09"
        ]
    );
    // an untyped bound reads as the series' type
    assert_eq!(
        ok(
            &mut s,
            "SELECT g FROM generate_series('2026-10-14'::timestamptz, '2026-10-14 12:00', '12 hours') g"
        ),
        ["2026-10-14 00:00:00+09", "2026-10-14 12:00:00+09"]
    );
    ok(&mut s, "SET TimeZone = 'America/New_York'");
    ok(&mut s, "CREATE TABLE ev (id int, at timestamptz)");
    ok(&mut s, "INSERT INTO ev VALUES (1, '2026-03-07 12:00')");
    assert_eq!(
        ok(
            &mut s,
            "SELECT e.id, g FROM ev e, LATERAL generate_series(e.at, e.at + interval '2 days', \
             '1 day') g ORDER BY 2"
        ),
        [
            "1|2026-03-07 12:00:00-05",
            "1|2026-03-08 12:00:00-04",
            "1|2026-03-09 12:00:00-04"
        ]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
