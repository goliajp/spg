//! 9.2.0 — a timestamptz meeting a timestamp or a date reads the zone-free
//! side as a wall clock in the session zone, as on PostgreSQL 18.6. SPG
//! compared the raw values, so in Asia/Tokyo `a = b` was false for equal
//! instants, a difference was nine hours out and WHERE kept the wrong
//! rows; a cast between the two in WHERE ignored the zone as well. In UTC
//! the answers happened to agree.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_timestamp_meets_a_timestamptz_in_the_session_zone() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "SET TimeZone = 'Asia/Tokyo'");
    ok(
        &mut s,
        "CREATE TABLE tz (id int, a timestamptz, b timestamp, d date)",
    );
    ok(
        &mut s,
        "INSERT INTO tz VALUES (1, '2020-01-01 00:00:00+00', '2020-01-01 09:00:00', '2020-01-01'), \
         (2, '2020-01-01 00:00:00+00', '2020-01-01 00:00:00', '2020-01-02')",
    );
    for (sql, want) in [
        (
            "SELECT '2020-01-01 00:00:00+00'::timestamptz = '2020-01-01 09:00:00'::timestamp, \
             '2020-01-01 00:00:00+00'::timestamptz - '2020-01-01 00:00:00'::timestamp, \
             greatest('2020-01-01 00:00:00+00'::timestamptz, '2020-01-01 08:00:00'::timestamp), \
             '2020-01-01'::date::timestamptz",
            "t|09:00:00|2020-01-01 09:00:00+09|2020-01-01 00:00:00+09\n",
        ),
        (
            "SELECT id, a = b, b = a, a > b, a IN (b), a BETWEEN b AND b, a = d, a < d FROM tz ORDER BY id",
            "1|t|t|f|t|t|f|f\n2|f|f|t|f|f|f|t\n",
        ),
        ("SELECT id FROM tz WHERE b = a", "1\n"),
        (
            "SELECT id FROM tz WHERE a = '2020-01-01 09:00:00'::timestamp ORDER BY id",
            "1\n2\n",
        ),
        ("SELECT id FROM tz WHERE a < d", "2\n"),
        (
            "SELECT id FROM tz t1 WHERE EXISTS (SELECT 1 FROM tz t2 WHERE t2.b = t1.a) ORDER BY id",
            "1\n2\n",
        ),
        (
            "SELECT count(*) FROM tz t1 JOIN tz t2 ON t1.a = t2.b",
            "2\n",
        ),
        (
            "SELECT id FROM tz WHERE a = b UNION ALL SELECT id + 10 FROM tz WHERE a <> b ORDER BY 1",
            "1\n12\n",
        ),
        (
            "SELECT coalesce(NULL::timestamptz, b), least(a, b) FROM tz ORDER BY id",
            "2020-01-01 09:00:00+09|2020-01-01 09:00:00+09\n\
             2020-01-01 00:00:00+09|2020-01-01 00:00:00+09\n",
        ),
        // a cast in WHERE reads the zone too
        (
            "SELECT id FROM tz WHERE b::timestamptz = '2020-01-01 00:00:00+00'",
            "1\n",
        ),
        (
            "SELECT id FROM tz WHERE a = '2020-01-01 09:00:00'::timestamptz ORDER BY id",
            "1\n2\n",
        ),
        (
            "SELECT id FROM tz WHERE a::timestamp = '2020-01-01 09:00:00' ORDER BY id",
            "1\n2\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "UPDATE tz SET d = NULL WHERE a = b");
    ok(&mut s, "DELETE FROM tz WHERE a <> b AND d IS NOT NULL");
    assert_eq!(rows(&mut s, "SELECT id, d FROM tz ORDER BY id"), "1|\n");
    ok(&mut s, "SET TimeZone = 'UTC'");
    assert_eq!(rows(&mut s, "SELECT id FROM tz WHERE a = b"), "");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The same reading inside a CTE, a derived table, `= ANY (ARRAY[…])` and
/// a PL/pgSQL condition.
#[test]
fn the_reading_holds_in_every_scope() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "SET TimeZone = 'Asia/Tokyo'");
    ok(
        &mut s,
        "CREATE TABLE tz (id int, a timestamptz, b timestamp)",
    );
    ok(
        &mut s,
        "INSERT INTO tz VALUES (1, '2020-01-01 00:00:00+00', '2020-01-01 09:00:00'), \
         (2, '2020-01-01 00:00:00+00', '2020-01-01 00:00:00')",
    );
    for sql in [
        "WITH c AS (SELECT * FROM tz) SELECT id FROM c WHERE a = b ORDER BY id",
        "SELECT id FROM (SELECT * FROM tz) s WHERE a = b ORDER BY id",
        "SELECT id FROM tz WHERE a = ANY (ARRAY[b]) ORDER BY id",
        "WITH c AS (SELECT id FROM tz WHERE a = b) SELECT id FROM c",
        "SELECT id FROM (SELECT id FROM tz WHERE a = b) s",
    ] {
        assert_eq!(rows(&mut s, sql), "1\n", "{sql}");
    }
    let sql = "DO $$ DECLARE x timestamptz := '2020-01-01 00:00:00+00'; \
               y timestamp := '2020-01-01 09:00:00'; BEGIN \
               IF x = y THEN RAISE NOTICE 'same'; ELSE RAISE NOTICE 'diff'; END IF; \
               RAISE NOTICE '%', x - y; END $$";
    let r = run(&mut s, sql, "");
    assert!(r.error.is_none(), "{:?}", r.error);
    assert_eq!(r.notices, ["same", "00:00:00"]);
    child.kill().unwrap();
    child.wait().unwrap();
}
