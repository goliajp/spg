//! 9.2.0 — `(start, end) OVERLAPS (start, end)` with an interval end reads
//! the end as the start plus the interval, in the session's zone for a
//! timestamptz: SPG compared the interval itself with the dates. A NULL
//! endpoint leaves the answer NULL only where the others cannot decide it,
//! and two periods starting together overlap. Expected values are
//! PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

#[test]
fn overlaps_answers_as_postgresql_does() {
    let mut db = Database::open_in_memory();
    db.execute("SET timezone = 'America/New_York'").unwrap();
    let mut wrong = Vec::new();
    for (expr, want) in [
        (
            "(date '2024-01-01', date '2024-01-10') overlaps (date '2024-01-05', null::date)",
            "true",
        ),
        (
            "(date '2024-01-01', date '2024-01-10') overlaps (date '2024-01-20', null::date)",
            "NULL",
        ),
        (
            "(date '2024-01-05', null::date) overlaps (date '2024-01-01', date '2024-01-10')",
            "true",
        ),
        (
            "(date '2024-01-20', null::date) overlaps (date '2024-01-01', date '2024-01-10')",
            "NULL",
        ),
        (
            "(null::date, null::date) overlaps (date '2024-01-01', date '2024-01-10')",
            "NULL",
        ),
        (
            "(date '2024-01-01', interval '5 days') overlaps (date '2024-01-05', interval '1 day')",
            "true",
        ),
        (
            "(date '2024-01-01', interval '4 days') overlaps (date '2024-01-05', interval '1 day')",
            "false",
        ),
        (
            "(timestamptz '2024-03-09 12:00', interval '1 day') overlaps (timestamptz '2024-03-10 11:30', interval '1 minute')",
            "true",
        ),
        (
            "(timestamptz '2024-03-09 12:00', interval '24 hours') overlaps (timestamptz '2024-03-10 11:30', interval '1 minute')",
            "true",
        ),
        (
            "(time '10:00', time '12:00') overlaps (time '11:00', interval '1 hour')",
            "true",
        ),
        (
            "(date '2024-01-10', date '2024-01-01') overlaps (date '2024-01-05', date '2024-01-06')",
            "true",
        ),
        (
            "(date '2024-01-01', date '2024-01-01') overlaps (date '2024-01-01', date '2024-01-02')",
            "true",
        ),
        (
            "(date '2024-01-01', date '2024-01-05') overlaps (date '2024-01-05', date '2024-01-06')",
            "false",
        ),
        (
            "(date '2024-01-01', null::date) overlaps (date '2024-01-01', null::date)",
            "NULL",
        ),
        (
            "(date '2024-01-01', date '2024-01-05') overlaps (null::date, date '2024-01-03')",
            "true",
        ),
        (
            "(date '2024-01-01', null::date) overlaps (date '2024-01-01', date '2024-01-05')",
            "NULL",
        ),
        (
            "(date '2024-01-01', date '2024-01-01') overlaps (date '2024-01-01', date '2024-01-01')",
            "true",
        ),
    ] {
        let sql = format!("SELECT coalesce(({expr})::text, 'NULL')");
        let got = db.query(&sql).map(|r| r[0][0].clone());
        if got.as_ref().ok() != Some(&Value::text(want)) {
            wrong.push(format!("{expr}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
