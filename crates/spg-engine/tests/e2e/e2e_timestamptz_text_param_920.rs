//! 9.2.0 — a statement parameter compared with or subtracted from a timestamptz reads as a
//! timestamptz, its offset kept, while beside a timestamp it keeps its wall clock. Expected
//! values are what PostgreSQL 18.6 answered for the same statements.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const CASES: &[(&str, &str)] = &[
    ("SET TIME ZONE 'UTC'", ""),
    ("PREPARE a AS SELECT tz = $1 FROM p", ""),
    ("EXECUTE a('2024-01-01 10:00+05')", "t"),
    ("PREPARE b AS SELECT (SELECT tz FROM p) = $1", ""),
    ("EXECUTE b('2024-01-01 10:00+05')", "t"),
    ("PREPARE c AS SELECT max(tz) - $1 FROM p", ""),
    ("EXECUTE c('2024-01-01 10:00+05')", "00:00:00"),
    ("PREPARE d AS SELECT count(*) FROM p WHERE tz = $1", ""),
    ("EXECUTE d('2024-01-01 10:00+05')", "1"),
    ("PREPARE e AS SELECT count(*) FROM p WHERE tz < $1", ""),
    ("EXECUTE e('2024-01-01 10:00+04')", "1"),
    ("PREPARE f AS SELECT ts = $1 FROM p", ""),
    ("EXECUTE f('2024-01-01 10:00+05')", "t"),
    ("SELECT (SELECT ts FROM p) = '2024-01-01 10:00+05'", "t"),
    ("SELECT (SELECT tz FROM p) = '2024-01-01 10:00+05'", "t"),
    ("SET TIME ZONE 'Asia/Tokyo'", ""),
    ("EXECUTE d('2024-01-01 14:00')", "1"),
];

#[test]
fn a_text_parameter_beside_a_timestamptz_keeps_its_offset() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE p (tz timestamptz, ts timestamp)",
        "INSERT INTO p VALUES ('2024-01-01 05:00+00', '2024-01-01 10:00')",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    let got: Vec<(&str, String)> = CASES.iter().map(|(q, _)| (*q, run(&mut e, q))).collect();
    let want: Vec<(&str, String)> = CASES.iter().map(|(q, v)| (*q, v.to_string())).collect();
    assert_eq!(got, want);
}

/// An argument declared timestamp, date or timestamptz meets the other kind as a constant of its
/// type does: the timestamp side is a wall clock in the session zone, at EXECUTE.
#[test]
fn a_declared_timestamp_argument_meets_a_timestamptz_in_the_session_zone() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE p (tz timestamptz, ts timestamp)",
        "INSERT INTO p VALUES ('2024-01-01 05:00+00', '2024-01-01 10:00')",
        "PREPARE a(timestamp) AS SELECT count(*) FROM p WHERE tz = $1",
        "PREPARE b(timestamptz) AS SELECT count(*) FROM p WHERE ts = $1",
        "PREPARE c(date) AS SELECT count(*) FROM p WHERE tz < $1",
        "PREPARE i(timestamp, timestamptz) AS INSERT INTO p VALUES ($1, $2)",
        "SET TIME ZONE 'Asia/Tokyo'",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    let cases: &[(&str, &str)] = &[
        ("EXECUTE a('2024-01-01 14:00')", "1"),
        ("EXECUTE b('2024-01-01 19:00')", "0"),
        ("EXECUTE b('2024-01-01 10:00')", "1"),
        ("EXECUTE c('2024-01-01')", "0"),
        ("EXECUTE c('2024-01-02')", "1"),
        ("EXECUTE i('2024-06-04 09:00', '2024-06-04 09:00+00')", ""),
        (
            "SELECT tz::text || ' ' || ts::text FROM p WHERE ts > '2024-02-01'",
            "2024-06-04 09:00:00+09 2024-06-04 18:00:00",
        ),
        ("SET TIME ZONE 'America/New_York'", ""),
        ("EXECUTE a('2024-01-01 00:00')", "1"),
        ("EXECUTE a('2024-01-01 14:00')", "0"),
    ];
    let got: Vec<(&str, String)> = cases.iter().map(|(q, _)| (*q, run(&mut e, q))).collect();
    let want: Vec<(&str, String)> = cases.iter().map(|(q, v)| (*q, v.to_string())).collect();
    assert_eq!(got, want);
}

/// A statement a release before 9.2.0 logged read an undeclared argument as its text, beside a
/// timestamptz too, so its replay selects the rows it selected then: 9.1.0 answered t and 0.
#[test]
fn an_older_release_log_reads_an_undeclared_argument_as_text() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE p (tz timestamptz, ts timestamp)",
        "INSERT INTO p VALUES ('2024-01-01 05:00+00', '2024-01-01 10:00')",
        "PREPARE a AS SELECT tz = $1 FROM p",
        "PREPARE d AS SELECT count(*) FROM p WHERE tz = $1",
        "SET TIME ZONE 'Asia/Tokyo'",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    let cases = [
        "EXECUTE a('2024-01-01 10:00+05')",
        "EXECUTE d('2024-01-01 14:00')",
    ];
    let now: Vec<String> = cases.iter().map(|q| run(&mut e, q)).collect();
    e.replay_as_older_release(true);
    let older: Vec<String> =
        spg_engine::replaying_committed(|| cases.iter().map(|q| run(&mut e, q)).collect());
    e.replay_as_older_release(false);
    assert_eq!(
        (now, older),
        (
            vec!["t".to_string(), "1".to_string()],
            vec!["t".to_string(), "0".to_string()]
        )
    );
}

/// A table the transaction created has its columns in the transaction's catalog: the casts
/// where a timestamp meets a timestamptz are written there too, for a constant and for a
/// declared argument alike. PostgreSQL 18.6 answered 1 to each.
#[test]
fn a_table_made_in_the_transaction_meets_a_timestamp_in_the_session_zone() {
    let mut e = Engine::new();
    let cases: &[(&str, &str)] = &[
        ("SET TIME ZONE 'Asia/Tokyo'", ""),
        ("BEGIN", ""),
        ("CREATE TABLE f7 (tz timestamptz, ts timestamp)", ""),
        (
            "INSERT INTO f7 VALUES ('2024-01-01 05:00+00', '2024-01-01 10:00')",
            "",
        ),
        (
            "SELECT count(*) FROM f7 WHERE tz = '2024-01-01 14:00'::timestamp",
            "1",
        ),
        (
            "PREPARE f7a(timestamp) AS SELECT count(*) FROM f7 WHERE tz = $1",
            "",
        ),
        ("EXECUTE f7a('2024-01-01 14:00')", "1"),
        (
            "PREPARE f7b(timestamptz) AS SELECT count(*) FROM f7 WHERE ts = $1",
            "",
        ),
        ("EXECUTE f7b('2024-01-01 10:00')", "1"),
        ("ROLLBACK", ""),
    ];
    let got: Vec<(&str, String)> = cases.iter().map(|(q, _)| (*q, run(&mut e, q))).collect();
    let want: Vec<(&str, String)> = cases.iter().map(|(q, v)| (*q, v.to_string())).collect();
    assert_eq!(got, want);
}

/// MySQL has no timestamptz: a DATETIME bound to a MySQL statement is bound as it was before
/// 9.2.0, in a session off UTC too. MySQL 9.7.4 answered 1, 1 and 2024 with `time_zone =
/// '+09:00'`, a DATETIME variable passed to `EXECUTE … USING`: the TIMESTAMP column is read in
/// the session's zone.
#[test]
fn a_mysql_datetime_argument_keeps_its_wall_clock() {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    for sql in [
        "SET sql_mode = 'STRICT_TRANS_TABLES'",
        "SET time_zone = '+09:00'",
        "CREATE TABLE m (t TIMESTAMP NULL, d DATETIME)",
        "INSERT INTO m VALUES ('2024-01-01 14:00:00', '2024-01-01 14:00:00')",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    let at = match e.execute("SELECT CAST('2024-01-01 14:00:00' AS DATETIME)") {
        Ok(spg_engine::QueryResult::Rows { rows, .. }) => rows[0].values[0].clone(),
        other => panic!("{other:?}"),
    };
    // the protocol's `?`, as the MySQL server numbers it
    let reads = [
        "SELECT count(*) FROM m WHERE t = $1",
        "SELECT count(*) FROM m WHERE d = $1",
        "SELECT $1 + 0",
    ];
    let got: Vec<String> = (reads.iter())
        .map(|sql| {
            let stmt = e.prepare_mysql_execute(sql, &[]).unwrap();
            match e.execute_mysql_binary(
                stmt,
                std::slice::from_ref(&at),
                spg_engine::IMPLICIT_TX,
                sql,
                spg_engine::CancelToken::none(),
            ) {
                Ok(spg_engine::QueryResult::Rows { rows, .. }) => {
                    spg_engine::eval::value_to_text(&rows[0].values[0])
                }
                other => format!("{other:?}"),
            }
        })
        .collect();
    assert_eq!(got, ["1", "1", "2024"], "{at:?}");
}
