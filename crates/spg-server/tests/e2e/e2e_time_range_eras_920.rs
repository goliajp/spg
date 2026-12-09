//! 9.2.0 — era fields, timestamptz input bounded by its instant, the session zone's clock at the
//! ends of the range, and an older release's julian expression index, as on PostgreSQL 18.6.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};
use crate::e2e_time_range_ends_920::{LAST, answers};

/// The era field reads `BC` / `AD` (dotted for `B.C.`), in any case, and refuses other text;
/// a timestamptz is bounded by its instant, not its day; `to_char` and `extract(julian …)` read
/// the session zone's clock, past an i64 too.
#[test]
fn eras_instants_and_local_clocks_at_the_ends() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "SET TIME ZONE 'UTC'");
    answers(
        &mut s,
        &[
            (
                "SELECT to_date('2024-01-01 bc', 'YYYY-MM-DD BC')",
                "2024-01-01 BC",
            ),
            (
                "SELECT to_date('2024-01-01 BC', 'YYYY-MM-DD AD')",
                "2024-01-01 BC",
            ),
            (
                "SELECT to_date('2024-01-01 AD', 'YYYY-MM-DD BC')",
                "2024-01-01",
            ),
            (
                "SELECT to_date('2024-01-01 b.c.', 'YYYY-MM-DD B.C.')",
                "2024-01-01 BC",
            ),
            (
                "SELECT to_date('2024-01-01', 'YYYY-MM-DD BC')",
                "2024-01-01",
            ),
            (
                "SELECT '4714-11-24 01:00:00+01 BC'::timestamptz",
                "4714-11-24 00:00:00+00 BC",
            ),
            (
                "SELECT '4714-11-23 23:00:00-01 BC'::timestamptz",
                "4714-11-24 00:00:00+00 BC",
            ),
        ],
    );
    for (sql, v, k) in [
        (
            "SELECT to_date('2024-01-01 XX', 'YYYY-MM-DD BC')",
            "XX",
            "BC",
        ),
        (
            "SELECT to_date('2024-01-01 B.C.', 'YYYY-MM-DD BC')",
            "B.C.",
            "BC",
        ),
        (
            "SELECT to_date('2024-01-01 BC', 'YYYY-MM-DD B.C.')",
            "BC",
            "B.C.",
        ),
        (
            "SELECT to_date('2024-01-01 XX', 'YYYY-MM-DD ad')",
            "XX",
            "ad",
        ),
        (
            "SELECT to_timestamp('2024-01-01 B.C', 'YYYY-MM-DD B.C.')",
            "B.C",
            "B.C.",
        ),
    ] {
        let (c, m, _) = refused(&mut s, sql);
        let want = format!("invalid value \"{v}\" for \"{k}\"");
        assert_eq!((c.as_str(), m), ("22007", want), "{sql}");
    }
    ok(&mut s, "CREATE TABLE fz (z timestamptz, t timestamp)");
    for sql in [
        "SELECT '4714-11-24 00:00:00+01 BC'::timestamptz",
        "SELECT '4714-11-23 22:59:59-01 BC'::timestamptz",
        "INSERT INTO fz (z) VALUES ('4714-11-24 00:59:59+01 BC')",
    ] {
        let (c, m, _) = refused(&mut s, sql);
        assert_eq!(c, "22008", "{sql}: {m}");
        assert!(
            m.starts_with("timestamp out of range: \"4714-11-2"),
            "{sql}: {m}"
        );
    }
    // a timestamp column keeps the wall clock and ignores the offset
    ok(
        &mut s,
        "INSERT INTO fz (t) VALUES ('2020-01-01 00:00:00+01'), ('4714-11-24 00:00:00+01 BC')",
    );
    assert_eq!(
        one(&mut s, "SELECT string_agg(t::text, ',' ORDER BY t) FROM fz"),
        "4714-11-24 00:00:00 BC,2020-01-01 00:00:00"
    );
    ok(&mut s, "SET TIME ZONE 'Asia/Tokyo'");
    answers(
        &mut s,
        &[
            (&format!("SELECT to_char({LAST}, 'YYYY')"), "294247"),
            (
                &format!(
                    "SELECT to_char({LAST}, 'YYYY-MM-DD HH24:MI:SS.US TZ OF J Q WW IW D DDD')"
                ),
                "294247-01-10 13:00:54.775806 JST +09 109192579 1 02 01 1 010",
            ),
            (
                &format!("SELECT to_char({LAST}, 'CC Y,YYY IYYY YY BC J')"),
                "2943 294,247 294247 47 AD 109192579",
            ),
            (
                &format!("SELECT extract(julian from {LAST})"),
                "109192579.54230064590277777778",
            ),
            (
                "SELECT extract(julian from timestamptz '2024-01-01 00:00+00')",
                "2460311.37500000000000000000",
            ),
            (
                "SELECT extract(julian from timestamptz '2024-01-01 15:00:00.123+00')",
                "2460312.000001423611111111111111",
            ),
            (
                "SELECT date_part('julian', timestamptz '2024-01-01 00:00+00')",
                "2460311.375",
            ),
        ],
    );
    ok(&mut s, "SET TIME ZONE 'America/New_York'");
    answers(
        &mut s,
        &[
            (
                "SELECT extract(julian from timestamptz '2024-01-01 00:00+00')",
                "2460310.79166666666666666667",
            ),
            (
                "SELECT extract(julian from timestamptz '4714-11-24 00:00:00+00 BC')",
                "-0.20557870370370370370",
            ),
        ],
    );
}
