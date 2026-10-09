//! 9.2.0 — a RANGE partitioned table keyed on an integer or a text column
//! is pruned by its WHERE, as one keyed on a timestamp already was.
//!
//! The pruner read only timestamp literals, so `WHERE k = 12` scanned every
//! partition of an integer-keyed table (the answer was right, the plan was
//! not PostgreSQL 18.6's). Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// The partitions EXPLAIN says it scans, in order.
fn scanned(s: &mut std::net::TcpStream, sql: &str) -> Vec<String> {
    ok(s, &format!("EXPLAIN (COSTS OFF) {sql}"))
        .iter()
        .filter_map(|l| l.split("Seq Scan on ").nth(1))
        .map(|l| l.split(' ').next().unwrap_or_default().to_string())
        .collect()
}

#[test]
fn integer_and_text_keys_prune() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE ri (k int, v text) PARTITION BY RANGE (k)",
        "CREATE TABLE ri1 PARTITION OF ri FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE ri2 PARTITION OF ri FOR VALUES FROM (10) TO (20)",
        "CREATE TABLE rt (s text) PARTITION BY RANGE (s)",
        "CREATE TABLE rt1 PARTITION OF rt FOR VALUES FROM ('a') TO ('m')",
        "CREATE TABLE rt2 PARTITION OF rt FOR VALUES FROM ('m') TO ('z')",
        "CREATE TABLE rt0 PARTITION OF rt FOR VALUES FROM ('0') TO ('a')",
        "INSERT INTO ri SELECT g, 'v' || g FROM generate_series(0, 19) g",
        "INSERT INTO rt VALUES ('b'), ('c'), ('q'), ('x'), ('1999')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, parts, count) in [
        ("SELECT * FROM ri WHERE k = 12", vec!["ri2"], "1"),
        ("SELECT * FROM ri WHERE k < 5", vec!["ri1"], "5"),
        (
            "SELECT * FROM ri WHERE k >= 10 AND k < 15",
            vec!["ri2"],
            "5",
        ),
        ("SELECT * FROM ri WHERE 10 <= k", vec!["ri2"], "10"),
        ("SELECT * FROM ri WHERE k > 9", vec!["ri1", "ri2"], "10"),
        ("SELECT * FROM ri WHERE k < 10", vec!["ri1"], "10"),
        (
            "SELECT * FROM ri WHERE k < 10 AND k <= 10",
            vec!["ri1"],
            "10",
        ),
        ("SELECT * FROM rt WHERE s = 'q'", vec!["rt2"], "1"),
        // partitions listed in the order of their bounds
        ("SELECT * FROM rt WHERE s < 'c'", vec!["rt0", "rt1"], "2"),
        ("SELECT * FROM rt WHERE s >= 'm'", vec!["rt2"], "2"),
        // compared as text, not as the date it reads as
        (
            "SELECT * FROM rt WHERE s >= '2026-01-01'",
            vec!["rt0", "rt1", "rt2"],
            "4",
        ),
    ] {
        assert_eq!(scanned(&mut s, sql), parts, "{sql}");
        let counted = sql.replacen('*', "count(*)", 1);
        assert_eq!(ok(&mut s, &counted), [count], "{counted}");
    }
    // a literal that is no integer prunes nothing: the scan refuses it
    for sql in [
        "SELECT * FROM ri WHERE k < 'abc'",
        "SELECT * FROM ri WHERE k > 'abc'",
    ] {
        let e = err(&mut s, sql);
        assert!(
            e.contains("invalid input syntax for type integer: \"abc\""),
            "{sql}: {e}"
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A text key that reads like a date is text: it routes and prunes by its
/// characters. SPG read `'2026-01-01'` as a timestamp, so such a row found
/// no partition of a text-keyed table.
#[test]
fn a_text_key_that_reads_like_a_date_is_text() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE rt (s text) PARTITION BY RANGE (s)",
        "CREATE TABLE rt0 PARTITION OF rt FOR VALUES FROM ('0') TO ('a')",
        "CREATE TABLE rt1 PARTITION OF rt FOR VALUES FROM ('a') TO ('z')",
        "INSERT INTO rt VALUES ('2026-01-01'), ('1999'), ('b')",
        "CREATE TABLE rd (s text) PARTITION BY RANGE (s)",
        "CREATE TABLE rd1 PARTITION OF rd FOR VALUES FROM ('2026-01-01') TO ('2026-12-31')",
        "INSERT INTO rd VALUES ('2026-05-05'), ('2026-1')",
        "CREATE TABLE ld (s text) PARTITION BY LIST (s)",
        "CREATE TABLE ld1 PARTITION OF ld FOR VALUES IN ('2026-01-01')",
        "INSERT INTO ld VALUES ('2026-01-01')",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, "SELECT tableoid::regclass, s FROM rt ORDER BY s"),
        ["rt0|1999", "rt0|2026-01-01", "rt1|b"]
    );
    assert_eq!(
        ok(&mut s, "SELECT tableoid::regclass, s FROM rd ORDER BY s"),
        ["rd1|2026-05-05", "rd1|2026-1"]
    );
    assert_eq!(ok(&mut s, "SELECT tableoid::regclass FROM ld"), ["ld1"]);
    assert_eq!(
        scanned(&mut s, "SELECT * FROM rt WHERE s < '2026-01-01'"),
        ["rt0"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
