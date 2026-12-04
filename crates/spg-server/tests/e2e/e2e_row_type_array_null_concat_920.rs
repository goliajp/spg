//! 9.2.0 — `||` between an array of a table's row type and a NULL of that
//! row type appends or prepends a NULL element, as it already did for a
//! type made by CREATE TYPE: `ARRAY[ROW(1,'a')::rr] || NULL::rr` answered
//! `{"(1,a)"}`, one element short. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_null_of_a_table_row_type_joins_an_array_of_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE rre (a int, b text)",
        "CREATE TABLE cae (id int, x rre[])",
        "INSERT INTO cae VALUES (1, ARRAY[ROW(1,'a')::rre])",
    ] {
        ok(&mut s, sql);
    }
    for (sql, expected) in [
        (
            "SELECT ARRAY[ROW(1,'a')::rre] || NULL::rre",
            "{\"(1,a)\",NULL}",
        ),
        (
            "SELECT NULL::rre || ARRAY[ROW(1,'a')::rre]",
            "{NULL,\"(1,a)\"}",
        ),
        ("SELECT x || NULL::rre FROM cae", "{\"(1,a)\",NULL}"),
        (
            "SELECT array_length(ARRAY[ROW(1,'a')::rre] || NULL::rre, 1)",
            "2",
        ),
    ] {
        assert_eq!(one(&mut s, sql), expected, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
