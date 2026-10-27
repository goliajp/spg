//! 9.2.0 — `array_fill` fills an array of the value's own type, as
//! PostgreSQL 18.6 does. SPG took int, bigint and text only (smallint came
//! back `integer[]`) and refused every other element type:
//! `array_fill(1::real, array[3])` was `unsupported element type real`.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn array_fill_fills_an_array_of_the_value_s_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for (value, dims, want) in [
        ("1::real", "3", "{1,1,1}|real[]"),
        ("1::smallint", "2", "{1,1}|smallint[]"),
        ("1.5::float8", "2", "{1.5,1.5}|double precision[]"),
        ("1.5", "2", "{1.5,1.5}|numeric[]"),
        ("true", "2", "{t,t}|boolean[]"),
        ("'2024-01-02'::date", "2", "{2024-01-02,2024-01-02}|date[]"),
        (
            "'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'::uuid",
            "1",
            "{a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11}|uuid[]",
        ),
        (
            "'{\"a\":1}'::jsonb",
            "2",
            "{\"{\\\"a\\\": 1}\",\"{\\\"a\\\": 1}\"}|jsonb[]",
        ),
        ("1::real", "0", "{}|real[]"),
        ("'a'::text", "2", "{a,a}|text[]"),
    ] {
        let call = format!("array_fill({value}, array[{dims}])");
        let sql = format!("select {call}, pg_typeof({call})");
        assert_eq!(ok(&mut s, &sql), [want], "{sql}");
    }
}
