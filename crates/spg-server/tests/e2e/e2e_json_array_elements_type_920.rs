//! 9.2.0 — `jsonb_array_elements`, `json_array_elements` and
//! `jsonb_path_query` yield jsonb / json values, not text: `jsonb_agg` over
//! them kept every element as a string (`["1", "\"a\""]`), `||` joined the
//! texts (`[1][2]`), and `pg_typeof` answered `text`. The `_text` forms stay
//! text. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn json_array_elements_are_json_values() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE je (id int, j jsonb, k json)");
    ok(
        &mut s,
        r#"INSERT INTO je VALUES (1, '[1,"a",{"b":2}]', '[1, "z"]')"#,
    );
    for (sql, expected) in [
        (
            "SELECT x || '[2]' FROM jsonb_array_elements('[[1]]'::jsonb) x",
            "[1, 2]",
        ),
        (
            r#"SELECT jsonb_agg(x), array_agg(x) FROM jsonb_array_elements('[1,"a"]'::jsonb) x"#,
            r#"[1, "a"]|{1,"\"a\""}"#,
        ),
        (
            r#"SELECT pg_typeof(array_agg(x)) FROM jsonb_array_elements('[1,"a"]'::jsonb) x"#,
            "jsonb[]",
        ),
        (
            r#"SELECT pg_typeof(array_agg(x)) FROM json_array_elements('[1,"a"]'::json) x"#,
            "json[]",
        ),
        (
            "SELECT pg_typeof(json_array_elements('[1]'::json)), pg_typeof(x) \
             FROM json_array_elements('[1]'::json) x",
            "json|json",
        ),
        (
            r#"SELECT json_agg(x) FROM json_array_elements('[1, "a" ,null]'::json) x"#,
            r#"[1, "a", null]"#,
        ),
        (
            r#"SELECT string_agg(pg_typeof(value)::text, ',') FROM jsonb_array_elements('[1,"a"]')"#,
            "jsonb,jsonb",
        ),
        (
            r#"SELECT string_agg(x || '|' || pg_typeof(x), ',') FROM jsonb_array_elements_text('[1,"a"]') x"#,
            "1|text,a|text",
        ),
        (
            r#"SELECT jsonb_agg(x) FROM jsonb_path_query('[1,"a"]', '$[*]') x"#,
            r#"[1, "a"]"#,
        ),
        (
            "SELECT x || '[3]' FROM jsonb_path_query('[[1]]', '$[*]') x",
            "[1, 3]",
        ),
        ("SELECT pg_typeof(jsonb_path_query('[1]', '$[*]'))", "jsonb"),
        (
            r#"SELECT string_agg(x::text, ',' ORDER BY x) FROM jsonb_array_elements('[3,1,"a"]') x"#,
            r#""a",1,3"#,
        ),
        (
            "SELECT string_agg(pg_typeof(e)::text, ',') FROM je, jsonb_array_elements(j) e",
            "jsonb,jsonb,jsonb",
        ),
        (
            "SELECT string_agg(pg_typeof(e)::text, ',') FROM je, json_array_elements(k) e",
            "json,json",
        ),
        (
            "SELECT id, jsonb_agg(e) FROM je, jsonb_array_elements(j) e GROUP BY id",
            r#"1|[1, "a", {"b": 2}]"#,
        ),
        (
            "SELECT t.a, e || '[0]', pg_typeof(e) \
             FROM (VALUES (1)) t(a), jsonb_array_elements('[[1]]') e",
            "1|[1, 0]|jsonb",
        ),
        (
            "SELECT string_agg(x::text, ',') FROM jsonb_array_elements('[1,2]') x, generate_series(1,1)",
            "1,2",
        ),
    ] {
        assert_eq!(one(&mut s, sql), expected, "{sql}");
    }
    let e = err(
        &mut s,
        r#"SELECT jsonb_array_elements('["a"]'::jsonb) || 'b'"#,
    );
    assert!(
        e.starts_with("22P02 invalid input syntax for type json"),
        "{e}"
    );
    ok(
        &mut s,
        "CREATE TABLE je2 AS SELECT x FROM jsonb_array_elements('[1]'::jsonb) x",
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
             WHERE attrelid = 'je2'::regclass AND attname = 'x'"
        ),
        "jsonb"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn json_set_returning_functions_report_the_rejected_shape() {
    let (child, mut session) = start(&unique_dir());
    let _child = crate::common::ChildGuard(child);
    for (sql, message) in [
        (
            r#"SELECT json_array_elements('{"a":1}')"#,
            "cannot call json_array_elements on a non-array",
        ),
        (
            "SELECT json_array_elements_text('1')",
            "cannot call json_array_elements_text on a scalar",
        ),
        (
            "SELECT * FROM json_each('[1]')",
            "cannot deconstruct an array as an object",
        ),
        (
            "SELECT * FROM json_each_text('1')",
            "cannot deconstruct a scalar",
        ),
    ] {
        let (code, main, _) = crate::e2e_error_position_900::refused(&mut session, sql);
        assert_eq!((code.as_str(), main.as_str()), ("22023", message), "{sql}");
    }
}
