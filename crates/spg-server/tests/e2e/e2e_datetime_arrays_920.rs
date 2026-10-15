//! 9.2.0 — arrays of dates, timestamps and timestamps with time zone meet
//! as they do on PostgreSQL 18.6.
//!
//! An untyped literal beside a timestamptz in `ARRAY[…]` was read as a
//! zone-less timestamp, `timestamptz[] || timestamptz` and the mixes with
//! dates concatenated as text, casts and assignments between these arrays
//! were refused, and `array_append` refused every array but text, integer
//! and bigint ones, and an integer array kept its type beside a wider
//! element. Expected values are PostgreSQL 18.6's for the same
//! statements.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn date_and_time_arrays_meet_in_the_session_zone() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "SET timezone = 'Asia/Tokyo'");
    for (sql, want) in [
        (
            "SELECT ARRAY['2026-01-01 00:00+09'::timestamptz, NULL, '2026-01-02']",
            r#"{"2026-01-01 00:00:00+09",NULL,"2026-01-02 00:00:00+09"}"#,
        ),
        (
            "SELECT pg_typeof(ARRAY['2026-01-01 00:00+09'::timestamptz, '2026-01-02 00:00+00'])",
            "timestamp with time zone[]",
        ),
        (
            "SELECT ARRAY['2026-01-01'::date, '2026-01-02 00:00+00'::timestamptz]",
            r#"{"2026-01-01 00:00:00+09","2026-01-02 09:00:00+09"}"#,
        ),
        (
            "SELECT ARRAY['2026-01-01'::timestamptz] || '2026-02-01 00:00+00'::timestamptz",
            r#"{"2026-01-01 00:00:00+09","2026-02-01 09:00:00+09"}"#,
        ),
        (
            "SELECT ARRAY['2026-01-01 00:00'::timestamp] || '2026-02-01 00:00+00'::timestamptz",
            r#"{"2026-01-01 00:00:00+09","2026-02-01 09:00:00+09"}"#,
        ),
        (
            "SELECT '2026-02-01 00:00+00'::timestamptz || ARRAY['2026-01-01'::date]",
            r#"{"2026-02-01 09:00:00+09","2026-01-01 00:00:00+09"}"#,
        ),
        (
            "SELECT NULL::timestamptz[] || '2026-01-02'::date",
            r#"{"2026-01-02 00:00:00+09"}"#,
        ),
        (
            "SELECT ARRAY['2026-01-01'::date, NULL]::timestamptz[]",
            r#"{"2026-01-01 00:00:00+09",NULL}"#,
        ),
        (
            "SELECT ARRAY['2026-01-01 00:00+00'::timestamptz]::timestamp[]",
            r#"{"2026-01-01 09:00:00"}"#,
        ),
        (
            "SELECT ARRAY['2026-01-01 20:00+00'::timestamptz]::date[]",
            "{2026-01-02}",
        ),
        (
            "SELECT ARRAY['-infinity'::timestamptz] || 'infinity'::date",
            "{-infinity,infinity}",
        ),
        (
            "SELECT array_prepend('2026-01-02'::date, ARRAY['2026-01-01 00:00+00'::timestamptz])",
            r#"{"2026-01-02 00:00:00+09","2026-01-01 09:00:00+09"}"#,
        ),
        (
            "SELECT array_append(ARRAY['2026-01-01 00:00+00'::timestamptz], '2026-01-02 00:00')",
            r#"{"2026-01-01 09:00:00+09","2026-01-02 00:00:00+09"}"#,
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_date_array_is_assigned_to_a_timestamptz_array_column() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "SET timezone = 'America/New_York'",
        "CREATE TABLE td (d date, z timestamptz, da date[], za timestamptz[])",
        "INSERT INTO td VALUES ('2026-03-08', '2026-11-01 06:30+00', \
         ARRAY['2026-03-08'::date, 'infinity'], NULL)",
        "UPDATE td SET za = ARRAY[d, '2026-01-01 05:00']",
        "CREATE TABLE tz2 (a timestamptz[])",
        "INSERT INTO tz2 SELECT da FROM td",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, "SELECT za FROM td"),
        [r#"{"2026-03-08 00:00:00-05","2026-01-01 00:00:00-05"}"#]
    );
    assert_eq!(
        ok(&mut s, "SELECT a FROM tz2"),
        [r#"{"2026-03-08 00:00:00-05",infinity}"#]
    );
    assert_eq!(
        ok(&mut s, "SELECT da || z FROM td"),
        [r#"{"2026-03-08 00:00:00-05",infinity,"2026-11-01 01:30:00-05"}"#]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn array_append_takes_every_element_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        ("SELECT array_append(ARRAY[1.5], 2.5)", "{1.5,2.5}"),
        ("SELECT array_append(ARRAY[1.5], '2')", "{1.5,2}"),
        ("SELECT array_prepend('t', ARRAY[false])", "{t,f}"),
        ("SELECT array_append(ARRAY[1.5::float8], 2)", "{1.5,2}"),
        ("SELECT array_append(ARRAY[1.5::real], 2)", "{1.5,2}"),
        (
            "SELECT array_append(ARRAY['2026-01-01'::date], '2026-01-02')",
            "{2026-01-01,2026-01-02}",
        ),
        (
            "SELECT array_append(ARRAY['12:00'::time], '13:00')",
            "{12:00:00,13:00:00}",
        ),
        (
            "SELECT array_append(ARRAY['1 day'::interval], '2 hours')",
            r#"{"1 day",02:00:00}"#,
        ),
        (
            "SELECT array_append(ARRAY['ab'::bytea], 'cd'::bytea)",
            r#"{"\\x6162","\\x6364"}"#,
        ),
        (
            "SELECT array_append(ARRAY['a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'::uuid], NULL)",
            "{a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11,NULL}",
        ),
        (
            "SELECT array_append(NULL::date[], '2026-01-02'::date)",
            "{2026-01-02}",
        ),
        (
            r#"SELECT array_append(ARRAY['{"a":1}'::jsonb], '2')"#,
            r#"{"{\"a\": 1}",2}"#,
        ),
        (
            "SELECT pg_typeof(array_append(ARRAY[1], 2::bigint))",
            "bigint[]",
        ),
        (
            "SELECT array_prepend(5000000000, ARRAY[1])",
            "{5000000000,1}",
        ),
        (
            "SELECT pg_typeof(array_append(ARRAY[1], NULL::bigint))",
            "bigint[]",
        ),
        (
            "SELECT pg_typeof(array_append(ARRAY[1], NULL::numeric))",
            "numeric[]",
        ),
        (
            "SELECT pg_typeof(array_prepend(NULL::float8, ARRAY[1]))",
            "double precision[]",
        ),
        (
            "SELECT pg_typeof(array_append(ARRAY[1], 2::smallint))",
            "integer[]",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
