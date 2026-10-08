//! 9.2.0 — array columns of every type take both spellings of an array,
//! and print as PostgreSQL prints them.
//!
//! A `bytea[]` or `money[]` column refused `'{…}'`, a `json[]` or `jsonb[]`
//! column refused both `'{…}'` and `ARRAY[…]`, a `numeric[]`, `time[]` or
//! `timetz[]` column refused `ARRAY[…]` (its elements went in as debug
//! text), and a `timestamptz[]` printed its elements without the quotes
//! their spaces need. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn array_columns_take_both_spellings() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (i, (ty, text, array, want)) in [
        ("numeric", "{1.5,2}", "ARRAY[1.5,2]", "{1.5,2}"),
        ("time", "{10:00}", "ARRAY['10:00'::time]", "{10:00:00}"),
        (
            "timetz",
            "{10:00+02}",
            "ARRAY['10:00+02'::timetz]",
            "{10:00:00+02}",
        ),
        (
            "timestamptz",
            "{\"2026-01-01 10:00+00\"}",
            "ARRAY['2026-01-01 10:00+00'::timestamptz]",
            "{\"2026-01-01 10:00:00+00\"}",
        ),
        (
            "bytea",
            "{\"\\\\x0102\"}",
            "ARRAY['\\x0102'::bytea]",
            "{\"\\\\x0102\"}",
        ),
        (
            "json",
            "{\"{\\\"a\\\":1}\"}",
            "ARRAY['{\"a\":1}'::json]",
            "{\"{\\\"a\\\":1}\"}",
        ),
        (
            "jsonb",
            "{\"{\\\"a\\\":1}\"}",
            "ARRAY['{\"a\":1}'::jsonb]",
            "{\"{\\\"a\\\": 1}\"}",
        ),
        ("money", "{1.5}", "ARRAY[1.5::money]", "{$1.50}"),
    ]
    .into_iter()
    .enumerate()
    {
        ok(&mut s, &format!("CREATE TABLE ar{i} (a {ty}[])"));
        ok(&mut s, &format!("INSERT INTO ar{i} VALUES ('{text}')"));
        ok(&mut s, &format!("INSERT INTO ar{i} VALUES ({array})"));
        assert_eq!(
            ok(&mut s, &format!("SELECT a FROM ar{i}")),
            [want, want],
            "{ty}"
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
