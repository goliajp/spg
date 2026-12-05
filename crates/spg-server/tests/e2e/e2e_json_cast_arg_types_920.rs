//! 9.2.0 — a jsonb function given a value cast to json (or a json
//! function given one cast to jsonb, or either given a text cast) has no
//! overload on PostgreSQL 18.6: `jsonb_typeof('1'::json)` raises 42883. A
//! json or jsonb constructor's result counts the same. SPG answered as if
//! the cast were not there.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn json_functions_refuse_a_cast_to_the_other_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for (sql, call) in [
        ("select jsonb_typeof('1'::json)", "jsonb_typeof(json)"),
        ("select jsonb_typeof(null::json)", "jsonb_typeof(json)"),
        (
            "select jsonb_array_length('[1]'::json)",
            "jsonb_array_length(json)",
        ),
        (
            "select * from jsonb_each('{\"a\":1}'::json)",
            "jsonb_each(json)",
        ),
        (
            "select jsonb_object_keys('{\"a\":1}'::json)",
            "jsonb_object_keys(json)",
        ),
        (
            "select jsonb_array_elements('[1]'::json)",
            "jsonb_array_elements(json)",
        ),
        (
            "select jsonb_pretty('{\"a\":1}'::json)",
            "jsonb_pretty(json)",
        ),
        (
            "select jsonb_strip_nulls('{\"a\":null}'::json)",
            "jsonb_strip_nulls(json)",
        ),
        (
            "select jsonb_extract_path('{\"a\":1}'::json, 'a')",
            "jsonb_extract_path(json, unknown)",
        ),
        (
            "select jsonb_set('{\"a\":1}'::json, '{a}', '2')",
            "jsonb_set(json, unknown, unknown)",
        ),
        ("select json_typeof('1'::jsonb)", "json_typeof(jsonb)"),
        (
            "select json_array_length('[1]'::jsonb)",
            "json_array_length(jsonb)",
        ),
        (
            "select * from json_each('{\"a\":1}'::jsonb)",
            "json_each(jsonb)",
        ),
        (
            "select json_object_keys('{\"a\":1}'::jsonb)",
            "json_object_keys(jsonb)",
        ),
        (
            "select json_array_elements('[1]'::jsonb)",
            "json_array_elements(jsonb)",
        ),
        (
            "select json_strip_nulls('{\"a\":null}'::jsonb)",
            "json_strip_nulls(jsonb)",
        ),
        (
            "select json_extract_path('{\"a\":1}'::jsonb, 'a')",
            "json_extract_path(jsonb, unknown)",
        ),
        ("select jsonb_typeof('1'::text)", "jsonb_typeof(text)"),
        ("select jsonb_typeof(to_json(1))", "jsonb_typeof(json)"),
        (
            "select jsonb_array_length(json_build_array(1,2))",
            "jsonb_array_length(json)",
        ),
        (
            "select json_array_length(jsonb_build_array(1,2))",
            "json_array_length(jsonb)",
        ),
    ] {
        assert_eq!(
            err_detail(&mut s, sql).0,
            format!("42883 function {call} does not exist"),
            "{sql}"
        );
    }
    for (sql, want) in [
        ("select jsonb_typeof('1')", "number"),
        ("select json_typeof('1')", "number"),
        ("select jsonb_typeof(to_jsonb(1))", "number"),
        ("select jsonb_typeof(to_json(1)::jsonb)", "number"),
        ("select json_typeof(to_jsonb(1)::json)", "number"),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
}
