//! 9.2.0 — `WHERE a >= '2020-01-03'::date` on an indexed timestamptz column
//! seeks the index, as on PostgreSQL 18.6: the date is read as midnight in
//! the session zone once per run, so a prepared or cached statement answers
//! for the zone in force when it runs. It used to scan the whole table.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;
use crate::e2e_utility_wire_shape_v7411::parse_describe_execute;

#[test]
fn a_date_bound_seeks_in_the_zone_of_each_run() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE ev (id int, a timestamptz)");
    ok(
        &mut s,
        "INSERT INTO ev SELECT g, '2020-01-01 00:00:00+00'::timestamptz + g * interval '1 hour' \
         FROM generate_series(1, 1000) g",
    );
    ok(&mut s, "CREATE INDEX ev_a ON ev (a)");
    ok(&mut s, "ANALYZE ev");
    let sql = "SELECT id FROM ev WHERE a >= '2020-02-10'::date";
    ok(&mut s, &format!("PREPARE q AS {sql}"));
    // a scan of ev counts in seq_scan; a seek does not
    let scans = "SELECT seq_scan FROM pg_stat_user_tables WHERE relname = 'ev'";
    let before = rows(&mut s, scans);
    for (zone, n) in [("Asia/Tokyo", 50), ("UTC", 41), ("America/New_York", 36)] {
        ok(&mut s, &format!("SET TimeZone = '{zone}'"));
        for run in [sql, "EXECUTE q"] {
            assert_eq!(rows(&mut s, run).lines().count(), n, "{zone}: {run}");
        }
        assert_eq!(
            parse_describe_execute(&mut s, sql).tag,
            format!("SELECT {n}"),
            "{zone}"
        );
    }
    assert_eq!(rows(&mut s, scans), before);
    let plan = rows(&mut s, &format!("EXPLAIN {sql}"));
    assert!(plan.contains("using ev_a"), "{plan}");
    child.kill().unwrap();
    child.wait().unwrap();
}
