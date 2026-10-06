//! 9.2.0 — an explicit cast PostgreSQL has no conversion for is refused
//! with its message, at the `::` or the `CAST` it is written with, and a
//! char(n) value converts through its text form. SPG answered `1::date`
//! with the day after the epoch, `4::int8::bool` with true and
//! `'1'::json::int` with 1, refused every cast from char(n), and wrote a
//! timestamptz and an inet into varchar without their zone and mask.
//! Columns of bit, varbit, xml and three array types listed type 0, and
//! `now()::date` was written as UTC's date whatever the session's zone.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_cast_with_no_conversion_is_refused() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, msg, at) in [
        ("SELECT 1::date", "cannot cast type integer to date", "::"),
        (
            "SELECT true::date",
            "cannot cast type boolean to date",
            "::",
        ),
        (
            "SELECT 4::int8::bool",
            "cannot cast type bigint to boolean",
            "::bool",
        ),
        (
            "SELECT '1'::json::int",
            "cannot cast type json to integer",
            "::int",
        ),
        (
            "SELECT TIMESTAMP '2020-01-01'::timetz",
            "cannot cast type timestamp without time zone to time with time zone",
            "::",
        ),
        (
            "SELECT 5::int2::money",
            "cannot cast type smallint to money",
            "::money",
        ),
        (
            "SELECT B'1'::int2",
            "cannot cast type bit to smallint",
            "::",
        ),
        (
            "SELECT CAST(1 AS date)",
            "cannot cast type integer to date",
            "CAST",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42846"), "{sql}");
        let want = (sql.find(at).unwrap() + 1).to_string();
        assert_eq!(field(&e.body, b'P'), Some(want), "{sql}");
    }
    let msgs = query(&mut s, "SELECT '8'::text::text[]");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
    assert_eq!(
        field(&e.body, b'M').as_deref(),
        Some("malformed array literal: \"8\"")
    );
    assert_eq!(
        field(&e.body, b'D').as_deref(),
        Some("Array value must start with \"{\" or dimension information.")
    );
    let _ = child.kill();
}

#[test]
fn a_cast_that_exists_converts() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    assert_eq!(
        one(
            &mut s,
            "SELECT '1'::char(3)::int || '|' || 3::int4::bool || '|' || '1.5'::char(4)::numeric \
             || '|' || '2020-01-02 03:04+00'::timestamptz::varchar || '|' \
             || '1.2.3.4'::inet::varchar || '|' || '1'::jsonb::int || '|' \
             || (now()::date = current_date)"
        ),
        "1|true|1.5|2020-01-02 03:04:00+00|1.2.3.4/32|1|true"
    );
    // a value whose expression the cast cannot type is judged by every
    // type it may hold: a timestamptz here
    ok(&mut s, "CREATE TABLE tz (x timestamptz)");
    ok(&mut s, "INSERT INTO tz VALUES ('2020-01-02 03:04:05+00')");
    ok(
        &mut s,
        "CREATE FUNCTION ftz() RETURNS timestamptz LANGUAGE sql \
         AS $$ SELECT TIMESTAMPTZ '2020-01-02 03:04:05+00' $$",
    );
    for sql in [
        "SELECT ftz()::timetz || '|' || ftz()::timetz",
        "SELECT max(x)::timetz || '|' || (array_agg(x))[1]::timetz FROM tz",
        "SELECT (CASE WHEN true THEN x END)::timetz || '|' || coalesce(x, x)::timetz FROM tz",
    ] {
        assert_eq!(one(&mut s, sql), "03:04:05+00|03:04:05+00", "{sql}");
    }
    ok(
        &mut s,
        "CREATE TABLE ct (a bit(3), b varbit, c xml, d money[], f interval[], g jsonb[])",
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(attname || ':' || atttypid, ' ' ORDER BY attnum) \
             FROM pg_attribute WHERE attrelid = 'ct'::regclass AND attnum > 0"
        ),
        "a:1560 b:1562 c:142 d:791 f:1187 g:3807"
    );
    let _ = child.kill();
}

/// The clock's reading written into a date or timestamp column is the
/// session zone's. Between the two zones one date differs from UTC's at
/// any hour.
#[test]
fn an_inserted_clock_reading_is_the_sessions() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE dz (z text, x date, y timestamp)",
        "SET TIME ZONE 'Pacific/Honolulu'",
        "INSERT INTO dz VALUES ('w', now()::date, now()::timestamp)",
        "SET TIME ZONE 'Pacific/Kiritimati'",
        "INSERT INTO dz VALUES ('e', now()::date, now()::timestamp)",
        "RESET TIME ZONE",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT current_setting('TimeZone') <> 'Pacific/Kiritimati'"
        ),
        "t"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT z || ':' || (x = (now() AT TIME ZONE CASE z WHEN 'w' THEN 'Pacific/Honolulu' \
             ELSE 'Pacific/Kiritimati' END)::date)::text FROM dz ORDER BY z"
        ),
        "e:true,w:true"
    );
    let _ = child.kill();
}
