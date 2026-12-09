//! 9.2.0 — a statement a release before 9.2.0 logged replays the date and timestamp arithmetic
//! that release ran: `to_date` read `BC` in the template as plain text, `make_date` and
//! `date + n` took any day an i32 holds, a timestamptz literal was bounded by its day, and
//! `extract(julian …)` read the UTC clock. This release refuses or answers them as PostgreSQL
//! 18.6 does; a committed row must still come back. Expected older values are what the published
//! 9.1.0 server answered for the same statements.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

/// `sql` run as recovery runs a statement a release before 9.2.0 logged.
fn older(e: &mut Engine, sql: &str) -> String {
    e.replay_as_older_release(true);
    let out = spg_engine::replaying_committed(|| run(e, sql));
    e.replay_as_older_release(false);
    out
}

const CASES: &[&str] = &[
    "to_date('2024-01-01 BC', 'YYYY-MM-DD BC')",
    "to_date('2024-01-01 XX', 'YYYY-MM-DD BC')",
    "make_date(5874898, 1, 1)",
    "date '5874897-12-31' + 1",
    "date '4714-11-24 BC' - 1",
];

#[test]
fn an_older_release_log_replays_its_dates_as_committed() {
    let mut e = Engine::new();
    assert_eq!(run(&mut e, "CREATE TABLE od (k int, d date)"), "");
    for (k, expr) in CASES.iter().enumerate() {
        let sql = format!("INSERT INTO od VALUES ({k}, {expr})");
        assert_eq!(older(&mut e, &sql), "", "{sql}");
    }
    assert_eq!(
        run(&mut e, "SELECT k, d FROM od ORDER BY k"),
        "0|2024-01-01\n1|2024-01-01\n2|5874898-01-01\n3|5874898-01-01\n4|4714-11-23 BC"
    );
    let now: Vec<String> = CASES
        .iter()
        .map(|expr| run(&mut e, &format!("SELECT {expr}")))
        .collect();
    assert_eq!(
        now,
        [
            "2024-01-01 BC",
            "ERROR:  22007: invalid value \"XX\" for \"BC\"\nDETAIL:  The given value did not match any of the allowed values for this field.",
            "ERROR:  22008: date out of range: 5874898-01-01",
            "ERROR:  22008: date out of range",
            "ERROR:  22008: date out of range",
        ]
    );
}

#[test]
fn an_older_release_log_replays_its_timestamps_as_committed() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE ot (k int, z timestamptz, j numeric)",
        "SET TIME ZONE 'Asia/Tokyo'",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    for sql in [
        "INSERT INTO ot VALUES (1, '4714-11-24 00:30:00+01 BC', NULL)",
        "INSERT INTO ot VALUES (2, NULL, extract(julian from timestamptz '2024-01-01 00:00+00'))",
    ] {
        assert_eq!(older(&mut e, sql), "", "{sql}");
    }
    assert_eq!(
        run(
            &mut e,
            "SELECT k, extract(epoch from z), j FROM ot ORDER BY k"
        ),
        "1|-210866805000.000000|\n2||2460311.00000000000000000000"
    );
    assert_eq!(
        run(&mut e, "SELECT '4714-11-24 00:30:00+01 BC'::timestamptz"),
        "ERROR:  22008: timestamp out of range: \"4714-11-24 00:30:00+01 BC\""
    );
    assert_eq!(
        run(
            &mut e,
            "SELECT extract(julian from timestamptz '2024-01-01 00:00+00')"
        ),
        "2460311.37500000000000000000"
    );
}

/// A MySQL DATETIME cast rounding past the last timestamp SPG holds is NULL with MySQL's
/// warning, as MySQL answers a DATETIME rounded past 9999-12-31 23:59:59.
#[test]
fn a_mysql_datetime_rounded_past_the_last_timestamp_is_null() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE mt (t timestamp)",
        "INSERT INTO mt VALUES ('294247-01-10 04:00:54.775806')",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    e.set_mysql_dialect(true);
    assert_eq!(
        run(
            &mut e,
            "SELECT CAST(t AS DATETIME) IS NULL, CAST(t AS DATETIME(3)) IS NULL FROM mt"
        ),
        "t|t"
    );
    assert_eq!(
        run(&mut e, "SHOW WARNINGS"),
        "Warning|1441|Datetime function: datetime field overflow\n\
         Warning|1441|Datetime function: datetime field overflow"
    );
}
