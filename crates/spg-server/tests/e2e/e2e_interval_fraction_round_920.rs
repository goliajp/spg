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
