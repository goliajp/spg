//! 9.2.0 — the alias of a table function returning a base type is that
//! value beside another FROM item, as PostgreSQL 18.6 has it:
//! `select e from t, jsonb_array_elements_text('[1,2]') e` is `1` and `2`
//! of type text. SPG answered `(1)` and `(2)`, records, whenever the
//! function's column was named `value` rather than after the alias.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_base_type_function_s_alias_is_its_value_beside_another_item() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table lt (id int)");
    ok(&mut s, "insert into lt values (1)");
    for (sql, want) in [
        (
            "select id, e from lt, lateral jsonb_array_elements_text('[1,2]') e order by 2",
            ["1|1", "1|2"],
        ),
        (
            "select e from lt, jsonb_array_elements_text('[1,2]') e order by 1",
            ["1", "2"],
        ),
        (
            "select e from lt, lateral json_array_elements_text('[1,2]') e order by 1",
            ["1", "2"],
        ),
        (
            "select e, pg_typeof(e) from lt, lateral jsonb_array_elements_text('[1,2]') e \
             order by 1",
            ["1|text", "2|text"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
}
