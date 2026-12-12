//! 9.2.0 — a float cast to a numeric wider than 38 digits keeps its value:
//! SPG once refused `1.5::float8::numeric(45,40)` with `overflows NUMERIC
//! range`. Expected values are PostgreSQL 18.6's.

use crate::common::ChildGuard;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_float_casts_to_a_wide_numeric() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    for (sql, want) in [
        (
            "SELECT 1.5::float8::numeric(45,40)",
            "1.5000000000000000000000000000000000000000",
        ),
        (
            "SELECT 1e30::float8::numeric(60,10)",
            "1000000000000000000000000000000.0000000000",
        ),
        (
            "SELECT 0.1::real::numeric(50,39)",
            "0.100000000000000000000000000000000000000",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
}
