//! 9.2.0 — an interval's seconds with more than six fractional digits.
//!
//! PostgreSQL 18.6 reads the fraction as a double and rounds its microseconds half to even, so
//! `'00:00:01.1234567'` is `.123457`, `'00:00:01.9999995'` a whole two seconds and
//! `'00:59:59.9999999'` an hour. SPG cut the clock and bare-number forms at six digits
//! (`.123456`, `01.999999`) and rounded the `seconds` unit half away from zero, so
//! `'1.1234565 seconds'` was `.123457` where PostgreSQL answers `.123456`. A number of seconds
//! reads its fraction alone and rounds only what is left below a microsecond, an exact half
//! down, so `'1.9999995'` keeps `.999999` where the clock's `01.9999995` is two seconds.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn seconds_past_six_digits_round_as_postgres_reads_them() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for (text, want) in [
        ("00:00:01.1234567", "00:00:01.123457"),
        ("00:00:01.1234565", "00:00:01.123456"),
        ("00:00:01.1234575", "00:00:01.123458"),
        ("00:00:01.9999995", "00:00:02"),
        ("-00:00:01.1234567", "-00:00:01.123457"),
        ("-00:00:01.9999995", "-00:00:02"),
        ("00:00:59.9999999", "00:01:00"),
        ("00:59:59.9999999", "01:00:00"),
        ("01:02:03.4999995", "01:02:03.5"),
        ("00:00:01.12345675", "00:00:01.123457"),
        ("1.1234567 seconds", "00:00:01.123457"),
        ("1.1234565 seconds", "00:00:01.123456"),
        ("-1.1234565 seconds", "-00:00:01.123456"),
        ("@ 1.1234567 secs ago", "-00:00:01.123457"),
        ("1.1234567", "00:00:01.123457"),
        ("0.0000015", "00:00:00.000001"),
        ("0.0000025", "00:00:00.000002"),
        ("-0.0000015", "-00:00:00.000001"),
        ("1.0000005", "00:00:01"),
        ("1.0000015 seconds", "00:00:01.000001"),
        ("1.5000005 sec", "00:00:01.5"),
        ("2 days 00:00:01.1234567", "2 days 00:00:01.123457"),
        ("0.1234575", "00:00:00.123457"),
        ("1.1234575 seconds", "00:00:01.123457"),
        ("1.9999995", "00:00:01.999999"),
        ("-1.9999995", "-00:00:01.999999"),
        ("+1.1234567", "00:00:01.123457"),
        (".1234567", "00:00:00.123457"),
        ("1.1234567 s 2 min", "00:02:01.123457"),
        ("1.12345678901234567890", "00:00:01.123457"),
    ] {
        for sql in [
            format!("SELECT '{text}'::interval"),
            format!("SELECT interval '{text}'"),
        ] {
            assert_eq!(one(&mut s, &sql), want, "{sql}");
        }
    }
    // the rounded value is what a column keeps, and a precision rounds it again
    ok(&mut s, "CREATE TABLE fr (i interval, p interval(3))");
    ok(
        &mut s,
        "INSERT INTO fr VALUES ('00:00:01.1234567', '00:00:01.1234567'), \
         ('00:00:01.9999995', '00:00:01.12345')",
    );
    assert_eq!(
        one(&mut s, "SELECT i, p FROM fr ORDER BY i"),
        "00:00:01.123457|00:00:01.123,00:00:02|00:00:01.123"
    );
}

#[test]
fn a_unit_fraction_rounds_its_microseconds_as_postgres_reads_them() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for (text, want) in [
        // what a microsecond leaves over rounds an exact half toward zero
        ("2.5 us", "00:00:00.000002"),
        ("-2.5 us", "-00:00:00.000002"),
        ("1.5 microseconds", "00:00:00.000001"),
        ("0.5 microsecond", "00:00:00"),
        ("3.5 usec", "00:00:00.000003"),
        (".5 us", "00:00:00"),
        ("0.0005 ms", "00:00:00"),
        ("0.0015 ms", "00:00:00.000001"),
        ("1.0000005 ms", "00:00:00.001"),
        ("123456789.0000005 ms", "34:17:36.789"),
        ("0.00000000833334 minute", "00:00:00.000001"),
        ("0.0000000083333 minute", "00:00:00"),
        ("2.000000000138889 hours", "02:00:00.000001"),
        ("0.0000000000057871 day", "00:00:00.000001"),
        ("1.5 weeks", "10 days 12:00:00"),
        ("1.33333333 months", "1 mon 9 days 23:59:59.99136"),
        // a fraction of a year is whole months, rounded half to even
        ("1.51 years", "1 year 6 mons"),
        ("1.04 year", "1 year"),
        ("1.0416667 year", "1 year 1 mon"),
        ("0.125 year", "2 mons"),
        ("0.5 decade", "5 years"),
        ("0.0001 century", "00:00:00"),
        ("0.00001 millennium", "00:00:00"),
        ("0.0025 ms", "00:00:00.000002"),
        ("-1.51 years", "-1 years -6 mons"),
        ("0.0416666667 year", "1 mon"),
        ("-0.125 year", "-2 mons"),
        ("2.5 decades", "25 years"),
        ("1.05 century", "105 years"),
        ("0.0005 millennium", "6 mons"),
        ("0.00041666 millennium", "5 mons"),
        ("-1.5 days", "-1 days -12:00:00"),
        ("0.5 week", "3 days 12:00:00"),
        ("-0.3333333 month", "-9 days -23:59:59.9136"),
    ] {
        let sql = format!("SELECT '{text}'::interval");
        assert_eq!(one(&mut s, &sql), want, "{sql}");
    }
}
