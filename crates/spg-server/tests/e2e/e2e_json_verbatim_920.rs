//! 9.2.0 — the json (not jsonb) set-returning functions hand back each
//! element and member value as the source wrote it: whitespace, escapes and
//! number spelling stay, and a duplicate key is a row of its own. SPG
//! re-serialised them as jsonb does (`{"a": 2}` for `{"a" : 2}`). The jsonb
//! forms stay normalised. Expected values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn json_elements_and_members_keep_their_source_text() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "create table jt (j json, b jsonb)",
        "insert into jt values ('[ 1 , { \"x\" : [ 1 , 2 ] } ]', '[ 1 , { \"x\" : [ 1 , 2 ] } ]')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, expected) in [
        (
            r#"select json_array_elements('[ 1 , {"a" : 2} , [ 3 ,4 ] , "x\u0041y" ]')"#,
            &[r#"1"#, r#"{"a" : 2}"#, "[ 3 ,4 ]", r#""x\u0041y""#][..],
        ),
        (
            r#"select coalesce(e, '<null>') from json_array_elements_text('[ null , true , 1e2 , -0.50 , "s\"q" , [ 1 ] ]') e"#,
            &["<null>", "true", "1e2", "-0.50", r#"s"q"#, "[ 1 ]"],
        ),
        (
            r#"select * from json_each('{ "a" : 1 , "a" : [ 2 ] , "b" : null , "c" : "x\ty" }')"#,
            &["a|1", "a|[ 2 ]", "b|null", r#"c|"x\ty""#],
        ),
        (
            r#"select * from json_each_text('{ "a" : 1 , "a" : [ 2 ] , "b" : null , "c" : "x\ty" , "d" : true }')"#,
            &["a|1", "a|[ 2 ]", "b|NULL", "c|x\ty", "d|true"],
        ),
        (
            r#"select e, n from json_array_elements('[ {"a" : 1} , [ 2 , 3 ] ]') with ordinality as t(e, n)"#,
            &[r#"{"a" : 1}|1"#, "[ 2 , 3 ]|2"],
        ),
        (
            "select e from jt, json_array_elements(jt.j) e",
            &["1", r#"{ "x" : [ 1 , 2 ] }"#],
        ),
        (
            "select json_array_elements(j) from jt",
            &["1", r#"{ "x" : [ 1 , 2 ] }"#],
        ),
        (
            "select k, v from jt, json_each(json_array_element(j, 1)) as e(k, v)",
            &["x|[ 1 , 2 ]"],
        ),
        (
            r#"select * from json_to_recordset('[ {"a" : 1 , "b" : { "c" : 2 }} ]') as x(a int, b json)"#,
            &[r#"1|{ "c" : 2 }"#],
        ),
        // jsonb stays normalised
        (
            "select e from jt, jsonb_array_elements(jt.b) e",
            &["1", r#"{"x": [1, 2]}"#],
        ),
        (
            "select jsonb_array_elements(b) from jt",
            &["1", r#"{"x": [1, 2]}"#],
        ),
        (
            r#"select * from jsonb_each('{ "a" : { "b" : 1 } }')"#,
            &[r#"a|{"b": 1}"#],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), expected, "{sql}");
    }
}
