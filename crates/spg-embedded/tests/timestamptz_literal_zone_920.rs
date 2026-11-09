//! 9.2.0 — an untyped literal compared with a timestamptz reads as a
//! timestamptz, a wall clock in the session's zone. Under a zone other
//! than UTC, `where t = '2024-01-02 09:00'` found nothing: the literal was
//! read in UTC, though the row stored from the same text was read in the
//! session's zone (9.1.0 too). Expected values are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

#[test]
fn an_untyped_literal_meets_a_timestamptz_in_the_sessions_zone() {
    let mut db = Database::open_in_memory();
    db.execute("SET timezone = 'Asia/Tokyo'").unwrap();
    db.execute("CREATE TABLE zp (d date, t timestamptz, ts timestamp)")
        .unwrap();
    db.execute("INSERT INTO zp VALUES ('2024-01-02', '2024-01-02 09:00', '2024-01-02 09:00')")
        .unwrap();
    let mut wrong = Vec::new();
    for (sql, want) in [
        (
            "SELECT count(*)::text FROM zp WHERE t = '2024-01-02 09:00'",
            "1",
        ),
        (
            "SELECT count(*)::text FROM zp WHERE '2024-01-02 09:00' = t",
            "1",
        ),
        (
            "SELECT count(*)::text FROM zp WHERE t IN ('2024-01-02 09:00', '2025-01-01')",
            "1",
        ),
        (
            "SELECT count(*)::text FROM zp WHERE t BETWEEN '2024-01-02 08:00' AND '2024-01-02 09:30'",
            "1",
        ),
        (
            "SELECT count(*)::text FROM zp WHERE t > '2024-01-02 08:59'",
            "1",
        ),
        (
            "SELECT count(*)::text FROM zp WHERE t = '2024-01-02 00:00+00'",
            "1",
        ),
        (
            "SELECT greatest(t, '2024-01-02 10:00')::text FROM zp",
            "2024-01-02 10:00:00+09",
        ),
        ("SELECT (t - '2024-01-02 08:00')::text FROM zp", "01:00:00"),
        (
            "SELECT count(*)::text FROM zp WHERE ts = '2024-01-02 09:00'",
            "1",
        ),
        (
            "SELECT count(*)::text FROM zp WHERE t IS NOT DISTINCT FROM '2024-01-02 09:00'",
            "1",
        ),
        (
            "SELECT count(*)::text FROM zp WHERE t <> '2024-01-02 09:00'",
            "0",
        ),
    ] {
        let got = db.query(sql).map(|r| r[0][0].clone());
        if got.as_ref().ok() != Some(&Value::text(want)) {
            wrong.push(format!("{sql}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A RANGE partition on a timestamptz reads its bounds, its routed rows
/// and its pruning constants in the session's zone: under Asia/Tokyo SPG
/// put '2024-01-02 08:30' in the next day's partition and lookups missed
/// it, even one with a typed literal.
#[test]
fn a_timestamptz_range_partition_reads_literals_in_the_sessions_zone() {
    let mut db = Database::open_in_memory();
    db.execute("SET timezone = 'Asia/Tokyo'").unwrap();
    for sql in [
        "CREATE TABLE ev (id int, at timestamptz) PARTITION BY RANGE (at)",
        "CREATE TABLE ev1 PARTITION OF ev FOR VALUES FROM ('2024-01-01 00:00+00') TO ('2024-01-02 00:00+00')",
        "CREATE TABLE ev2 PARTITION OF ev FOR VALUES FROM ('2024-01-02 00:00+00') TO ('2024-01-03 00:00+00')",
        "INSERT INTO ev VALUES (1, '2024-01-02 08:30'), (2, '2024-01-02 09:30'), (3, '2024-01-01 12:00')",
        "CREATE TABLE eb (id int, at timestamptz) PARTITION BY RANGE (at)",
        "CREATE TABLE eb1 PARTITION OF eb FOR VALUES FROM ('2024-01-01') TO ('2024-01-02')",
        "CREATE TABLE eb2 PARTITION OF eb FOR VALUES FROM ('2024-01-02') TO ('2024-01-03')",
        "INSERT INTO eb VALUES (1, '2024-01-02 08:30'), (2, '2024-01-01 23:30+00'), (3, '2024-01-01 14:59+00')",
    ] {
        db.execute(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    let mut wrong = Vec::new();
    for (sql, want) in [
        (
            "SELECT count(*)::text FROM ev WHERE at = '2024-01-02 08:30'",
            "1",
        ),
        (
            "SELECT count(*)::text FROM ev WHERE at >= '2024-01-02 08:00' AND at < '2024-01-02 10:00'",
            "2",
        ),
        (
            "SELECT count(*)::text FROM ev WHERE at < '2024-01-02 09:00'",
            "2",
        ),
        (
            "SELECT count(*)::text FROM ev WHERE at = timestamptz '2024-01-02 08:30'",
            "1",
        ),
        (
            "SELECT string_agg(tableoid::regclass::text || ':' || id, ',' ORDER BY id) FROM ev",
            "ev1:1,ev2:2,ev1:3",
        ),
        (
            "SELECT string_agg(tableoid::regclass::text || ':' || id, ',' ORDER BY id) FROM eb",
            "eb2:1,eb2:2,eb1:3",
        ),
        (
            "SELECT count(*)::text FROM eb WHERE at >= '2024-01-02'",
            "2",
        ),
    ] {
        let got = db.query(sql).map(|r| r[0][0].clone());
        if got.as_ref().ok() != Some(&Value::text(want)) {
            wrong.push(format!("{sql}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // and prunes by the instant: 08:00 in Tokyo is still the first day in UTC
    let plan = db
        .query("EXPLAIN SELECT * FROM ev WHERE at < '2024-01-02 08:00'")
        .unwrap()
        .iter()
        .map(|r| format!("{:?}", r[0]))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(plan.contains("ev1") && !plan.contains("ev2"), "{plan}");
}

/// A timestamptz read down to a time, built from fields, or a series bound
/// given as text is a wall clock in the session's zone; SPG read each in
/// UTC (`t::time` gave 06:30 for 01:30 in New York).
#[test]
fn times_fields_and_series_bounds_read_in_the_sessions_zone() {
    let mut db = Database::open_in_memory();
    db.execute("SET timezone = 'America/New_York'").unwrap();
    db.execute("CREATE TABLE tz (id int, t timestamptz)")
        .unwrap();
    db.execute(
        "INSERT INTO tz VALUES (1, '2024-03-10 01:30'), (2, '2024-03-10 03:30'), \
         (4, '2024-07-01 23:30'), (5, '2024-01-01 00:00+00')",
    )
    .unwrap();
    let mut wrong = Vec::new();
    for (sql, want) in [
        (
            "SELECT string_agg(t::time::text, ',' ORDER BY id) FROM tz",
            "01:30:00,03:30:00,23:30:00,19:00:00",
        ),
        // 02:30 falls in the hour the clocks skip, read as PostgreSQL does
        (
            "SELECT make_timestamptz(2024, 3, 10, 2, 30, 0)::text",
            "2024-03-10 03:30:00-04",
        ),
        (
            "SELECT make_timestamptz(2024, 7, 1, 12, 0, 0)::text",
            "2024-07-01 12:00:00-04",
        ),
        // a time beside a timestamp is an interval of its length
        (
            "SELECT (timestamptz '2024-03-10 01:30' + time '01:00')::text || ' ' || \
             (time '01:00' + timestamptz '2024-03-10 01:30')::text || ' ' || \
             (timestamptz '2024-03-10 03:30' - time '01:00')::text",
            "2024-03-10 03:30:00-04 2024-03-10 03:30:00-04 2024-03-10 01:30:00-05",
        ),
        (
            "SELECT (timestamp '2024-03-10 01:30' + time '01:00')::text || ' ' || \
             pg_typeof(timestamp '2024-01-01' + time '01:00')::text",
            "2024-03-10 02:30:00 timestamp without time zone",
        ),
        // with a precision too, either way
        (
            "SELECT (timestamptz '2024-03-09 12:00:00.7')::timestamp(0)::text || ' ' || \
             (timestamptz '2024-03-09 12:00:00.7')::time(0)::text",
            "2024-03-09 12:00:01 12:00:01",
        ),
        (
            "SELECT '2024-03-10 01:30:12.6'::timestamptz(0)::text",
            "2024-03-10 01:30:13-05",
        ),
        (
            "SELECT cast('2024-07-01 12:00' AS timestamp(3) with time zone)::text",
            "2024-07-01 12:00:00-04",
        ),
        (
            "SELECT string_agg(g::text, ',') FROM generate_series(timestamptz '2024-03-09', \
             '2024-03-11', interval '1 day') g",
            "2024-03-09 00:00:00-05,2024-03-10 00:00:00-05,2024-03-11 00:00:00-04",
        ),
    ] {
        let got = db.query(sql).map(|r| r[0][0].clone());
        if got.as_ref().ok() != Some(&Value::text(want)) {
            wrong.push(format!("{sql}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
