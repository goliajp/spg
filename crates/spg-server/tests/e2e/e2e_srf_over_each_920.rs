//! 9.2.0 — a set-returning function in the select list expands over a
//! `jsonb_each` / `json_each` / `jsonb_each_text` FROM item. It came back
//! once, unexpanded (`{1,2}|a`), or as `function generate_series(integer,
//! integer) does not exist`. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn select_list_srf_expands_over_each() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, expected) in [
        (
            r#"SELECT jsonb_array_elements('[1,2]'), k FROM jsonb_each('{"a":1}') e(k,v)"#,
            "1|a,2|a",
        ),
        (
            r#"SELECT generate_series(1,2), k, v FROM jsonb_each_text('{"a":"1"}') e(k,v)"#,
            "1|a|1,2|a|1",
        ),
        (
            r#"SELECT unnest(ARRAY[10,20]), k FROM json_each('{"a":1,"b":2}') e(k,v)"#,
            "10|a,20|a,10|b,20|b",
        ),
        (
            r#"SELECT generate_series(1,2) g, unnest(ARRAY['a','b','c']) h, k FROM jsonb_each('{"a":1}') e(k,v)"#,
            "1|a|a,2|b|a,NULL|c|a",
        ),
        (
            r#"SELECT generate_series(1,2)+1, k FROM jsonb_each('{"a":1}') e(k,v)"#,
            "2|a,3|a",
        ),
        (
            r#"SELECT jsonb_array_elements('[1,2]') || '[9]', k FROM jsonb_each('{"a":1}') e(k,v)"#,
            "[1, 9]|a,[2, 9]|a",
        ),
        (
            r#"SELECT upper(unnest(ARRAY['a','b'])), k FROM json_each('{"z":1}') e(k,v)"#,
            "A|z,B|z",
        ),
        (
            r#"SELECT k, generate_series(1,2) g FROM jsonb_each('{"b":1,"a":2}') e(k,v) ORDER BY 1, 2 DESC"#,
            "a|2,a|1,b|2,b|1",
        ),
        (
            r#"SELECT pg_typeof(generate_series(1,2)), pg_typeof(jsonb_array_elements('[1]')), k FROM jsonb_each('{"a":1}') e(k,v)"#,
            "integer|jsonb|a,integer|jsonb|a",
        ),
        (
            r#"SELECT generate_series(1,3), k FROM jsonb_each('{"a":1,"b":2}') e(k,v) WHERE v = '2' LIMIT 2"#,
            "1|b,2|b",
        ),
        (
            r#"SELECT DISTINCT generate_series(1,2) % 2, k FROM json_each_text('{"a":"1"}') e(k,v) ORDER BY 1"#,
            "0|a,1|a",
        ),
        (
            r#"SELECT k, jsonb_array_elements(v) FROM jsonb_each('{"a":[1,2],"b":[3]}') e(k,v)"#,
            "a|1,a|2,b|3",
        ),
        (
            r#"SELECT key, unnest(ARRAY[1,2]) FROM jsonb_each('{"a":1}')"#,
            "a|1,a|2",
        ),
        (
            r#"SELECT count(*) FROM jsonb_each('{"a":1,"b":2}') e(k,v)"#,
            "2",
        ),
    ] {
        assert_eq!(one(&mut s, sql), expected, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
