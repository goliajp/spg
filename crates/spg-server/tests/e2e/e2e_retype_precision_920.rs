//! 9.2.0 — `ALTER COLUMN … TYPE` to a time, timestamp or interval type with a precision above 6.
//!
//! PostgreSQL 18.6 keeps precision 6 and warns 22023 twice per retyped column: placed at the type
//! name as the type is bound, and again, unplaced, as the new row is described, every bound
//! warning of the statement before the first described one. It binds the type only once the table
//! and the column are found, so a missing one is refused without a warning. SPG kept precision 6
//! and said nothing. Every expected answer is PostgreSQL 18.6's, measured over the wire.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::query;
use crate::e2e_table_locks_920::{ok, unique_dir};
use crate::e2e_timestamp_column_precision_920::{answered, bound, described, error};

const SUFFIX: &str = "precision reduced to maximum allowed, 6";

fn warned_twice(kind: &str, at: usize) -> Vec<String> {
    let message = format!("{kind} {SUFFIX}");
    vec![
        bound(&message, at),
        described(&message),
        "COMPLETE ALTER TABLE".into(),
    ]
}

#[test]
fn a_retyped_column_warns_as_postgres_does() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "CREATE TABLE at1 (a time, b timetz, c interval, d timestamp, e timestamptz)",
    );
    for (sql, kind, at) in [
        ("ALTER TABLE at1 ALTER COLUMN a TYPE time(7)", "TIME(7)", 37),
        (
            "ALTER TABLE at1 ALTER COLUMN b TYPE timetz(7)",
            "TIME(7) WITH TIME ZONE",
            37,
        ),
        (
            "ALTER TABLE at1 ALTER COLUMN c TYPE interval(7)",
            "INTERVAL(7)",
            37,
        ),
        (
            "ALTER TABLE at1 ALTER COLUMN d TYPE timestamp(7)",
            "TIMESTAMP(7)",
            37,
        ),
        (
            "ALTER TABLE at1 ALTER COLUMN e TYPE timestamptz(7)",
            "TIMESTAMP(7) WITH TIME ZONE",
            37,
        ),
        (
            "ALTER TABLE at1 ALTER a TYPE pg_catalog.time(7)",
            "TIME(7)",
            30,
        ),
        (
            "ALTER TABLE at1 ALTER COLUMN a TYPE time(7) USING a::time",
            "TIME(7)",
            37,
        ),
    ] {
        assert_eq!(
            answered(&query(&mut s, sql)),
            warned_twice(kind, at),
            "{sql}"
        );
    }
    let sql =
        "ALTER TABLE at1 ALTER COLUMN a SET DATA TYPE time(9), ALTER COLUMN c TYPE interval(8)";
    let (time9, interval8) = (format!("TIME(9) {SUFFIX}"), format!("INTERVAL(8) {SUFFIX}"));
    assert_eq!(
        answered(&query(&mut s, sql)),
        [
            bound(&time9, 46),
            bound(&interval8, 75),
            described(&time9),
            described(&interval8),
            "COMPLETE ALTER TABLE".into(),
        ],
        "{sql}"
    );
    for (sql, refusal) in [
        (
            "ALTER TABLE nosuch ALTER COLUMN a TYPE time(7)",
            "42P01 relation \"nosuch\" does not exist",
        ),
        (
            "ALTER TABLE at1 ALTER COLUMN nosuch TYPE time(7)",
            "42703 column \"nosuch\" of relation \"at1\" does not exist",
        ),
    ] {
        assert_eq!(answered(&query(&mut s, sql)), [error(refusal)], "{sql}");
    }
    // a session that hides warnings gets none
    ok(&mut s, "SET client_min_messages = error");
    let sql = "ALTER TABLE at1 ALTER COLUMN a TYPE time(8)";
    assert_eq!(
        answered(&query(&mut s, sql)),
        ["COMPLETE ALTER TABLE"],
        "{sql}"
    );
    ok(&mut s, "RESET client_min_messages");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(format_type(atttypid, atttypmod), ',' ORDER BY attnum) \
             FROM pg_attribute WHERE attrelid = 'at1'::regclass AND attnum > 0"
        ),
        "time(6) without time zone,time(6) with time zone,interval(6),\
         timestamp(6) without time zone,timestamp(6) with time zone"
    );
}
