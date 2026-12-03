//! 9.2.0 — a float became a numeric by its binary value: 1.005 was 1.00 in
//! numeric(5,2) and 0.1 + 0.2 was 0.30000000000000004. PostgreSQL writes it
//! in decimal first, with 15 digits for `float8` and 6 for `float4`; MySQL
//! with every digit that tells the DOUBLE apart. Expected values are
//! PostgreSQL 18.6's and MySQL 9.7.4's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_float_becomes_a_numeric_by_its_decimal_digits() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "SELECT (0.1::float8 + 0.2::float8)::numeric, 1.005::float8::numeric(5,2), \
             1.005::float4::numeric(5,2), 2.675::float8::numeric(5,2), \
             0.1::float4::numeric(20,10), 123456789.123456789::float8::numeric(30,15)",
            "0.3|1.01|1.01|2.68|0.1000000000|123456789.123457000000000",
        ),
        (
            "SELECT 1e15::float8::numeric, 1e16::float8::numeric, \
             1.2345678901234567e20::float8::numeric, 1e-20::float8::numeric, \
             1e300::float8::numeric = 1e300, 1e-5::float4::numeric, \
             1.2345678e10::float4::numeric, (-1.2345678e10)::float4::numeric(20,2)",
            "1000000000000000|10000000000000000|123456789012346000000|0.00000000000000000001|t|\
             0.00001|12345700000|-12345700000.00",
        ),
        (
            "SELECT 1e39::float8::numeric(1,-39), 5::float8::numeric(5,-40), 0::float8::numeric, \
             'NaN'::float8::numeric, '-Infinity'::float8::numeric, 100::float4::numeric",
            "1000000000000000000000000000000000000000|0|0|NaN|-Infinity|100",
        ),
        (
            "SELECT 99999999999999999::float8::numeric(5,2)",
            "ERROR:  22003: unsupported: numeric field overflow\nDETAIL:  A field with precision 5, \
             scale 2 must round to an absolute value less than 10^3.",
        ),
        (
            "CREATE TABLE t (a numeric(5,2), b numeric, c numeric GENERATED ALWAYS AS \
             (f::numeric) STORED, f float8)",
            "",
        ),
        (
            "INSERT INTO t (a, b, f) VALUES (1.005::float8, 0.1::float8 + 0.2::float8, 1.1 + 2.2::float8)",
            "",
        ),
        ("UPDATE t SET a = a + 1, b = 2.675::float4", ""),
        ("INSERT INTO t (a, b) SELECT f, f FROM t", ""),
        (
            "SELECT a, b, c FROM t ORDER BY a",
            "2.01|2.675|3.3\n3.30|3.3|",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn a_mysql_decimal_takes_every_digit_of_a_double() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for (sql, want) in [
        (
            "SELECT CAST(0.1e0 + 0.2e0 AS DECIMAL(20,17)), CAST(1.005e0 AS DECIMAL(5,2)), \
             CAST(2.675e0 AS DECIMAL(5,2)), CAST(1.2345678901234567e0 AS DECIMAL(40,30))",
            "0.30000000000000004|1.01|2.68|1.234567890123456700000000000000",
        ),
        (
            "CREATE TABLE d (a DECIMAL(5,2), b DECIMAL(20,17), f FLOAT, g DECIMAL(20,10))",
            "",
        ),
        ("INSERT INTO d VALUES (1.005e0, 0.1e0 + 0.2e0, 0.1, 0)", ""),
        ("UPDATE d SET g = f", ""),
        (
            "SELECT a, b, g FROM d",
            "1.01|0.30000000000000004|0.1000000015",
        ),
        ("SELECT CAST(f AS DECIMAL(20,10)) FROM d", "0.1000000015"),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
