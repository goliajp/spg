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
