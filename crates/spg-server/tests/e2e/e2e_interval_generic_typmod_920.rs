//! 9.2.0 — `pg_catalog.interval(n)` and `"interval"(n)` are not the keyword `interval`.
//!
//! PostgreSQL 18.6 reads their first number as the packed field mask, not a precision:
//! `'1'::pg_catalog.interval(9)` is refused with 22023 `invalid INTERVAL type modifier` at the
//! type name, `(6)` is YEAR TO MONTH so `'1'` is a month, and `(32767, 2)` every field with
//! precision 2. SPG read the number as a precision, warning and answering `00:00:01`, and a
//! quoted `"interval"(n)` was a syntax error.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{at, query, refused};
use crate::e2e_table_locks_920::unique_dir;
use crate::e2e_timestamp_column_precision_920::{answered, described};

#[test]
fn a_qualified_interval_reads_a_field_mask() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for (sql, name, msg) in [
        (
            "SELECT '1'::pg_catalog.interval(9)",
            "pg_catalog",
            "invalid INTERVAL type modifier",
        ),
        (
            "SELECT '1'::pg_catalog.interval(7)",
            "pg_catalog",
            "invalid INTERVAL type modifier",
        ),
        (
            "SELECT '1'::pg_catalog.interval(-1)",
            "pg_catalog",
            "invalid INTERVAL type modifier",
        ),
        (
            "SELECT '1'::\"interval\"(9)",
            "\"interval\"",
            "invalid INTERVAL type modifier",
        ),
        (
            "SELECT CAST('1' AS pg_catalog.interval(9))",
            "pg_catalog",
            "invalid INTERVAL type modifier",
        ),
        (
            "SELECT '1'::pg_catalog.interval(9, -1)",
            "pg_catalog",
            "invalid INTERVAL type modifier",
        ),
        (
            "SELECT '1'::pg_catalog.interval(1, 2, 3)",
            "pg_catalog",
            "invalid INTERVAL type modifier",
        ),
        (
            "SELECT '1'::pg_catalog.interval(32767, -1)",
            "pg_catalog",
            "INTERVAL(-1) precision must not be negative",
        ),
    ] {
        assert_eq!(
            refused(&mut s, sql),
            ("22023".into(), msg.into(), Some(at(sql, name))),
            "{sql}"
        );
    }
    for (sql, want) in [
        ("SELECT '1'::pg_catalog.interval(6)", "1 mon"),
        ("SELECT '1'::pg_catalog.interval(4)", "1 year"),
        ("SELECT '1'::pg_catalog.interval(2)", "1 mon"),
        ("SELECT '1 2'::pg_catalog.interval(1032)", "1 day 02:00:00"),
        ("SELECT '1'::pg_catalog.interval(32767)", "00:00:01"),
        ("SELECT '1'::pg_catalog.interval(6, 2)", "1 mon"),
        (
            "SELECT '1.2345'::pg_catalog.interval(32767, 2)",
            "00:00:01.23",
        ),
        ("SELECT '1.23456'::\"interval\"(4096, 2)", "00:00:01.23"),
        (
            "SELECT pg_typeof('1'::pg_catalog.interval(7176, 3))::text",
            "interval",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    // PostgreSQL also places this warning at the type name; SPG places no cast's warning yet
    let sql = "SELECT '1.2345'::pg_catalog.interval(4096, 9)";
    let answer = answered(&query(&mut s, sql));
    assert_eq!(answer.len(), 2, "{sql}: {answer:?}");
    assert!(
        answer[0].starts_with(&described(
            "INTERVAL(9) precision reduced to maximum allowed, 6"
        )),
        "{sql}: {answer:?}"
    );
    assert_eq!(answer[1], "COMPLETE SELECT 1", "{sql}");
    assert_eq!(one(&mut s, sql), "00:00:01.2345", "{sql}");
}
