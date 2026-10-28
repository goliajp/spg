//! 9.2.0 — a json function takes json and a jsonb function jsonb, as on
//! PostgreSQL 18.6: given a text, or the other of the two, there is no
//! such function. SPG parsed a text as JSON and answered, and refused a
//! jsonb `json_each` with its own debug dump of the value
//! (`Array([NumberText("1"), …])`). `generate_series` takes no text either.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn json_functions_take_their_own_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "create table lt (s text, j json, b jsonb, n int)",
        "insert into lt values ('[1,2]', '[1,2]', '[1,2]', 1)",
        "create table t2 (s jsonb)",
        "insert into t2 values ('[7,8]')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, call) in [
        (
            "select e from lt, lateral jsonb_array_elements(lt.s) e",
            "jsonb_array_elements(text)",
        ),
        (
            "select x from lt, lateral (select jsonb_array_elements(lt.s) as x) q",
            "jsonb_array_elements(text)",
        ),
        (
            "select x from lt, lateral (select * from jsonb_array_elements(lt.s) as x) q",
            "jsonb_array_elements(text)",
        ),
        (
            "select jsonb_array_elements(s) from lt",
            "jsonb_array_elements(text)",
        ),
        (
            "select json_array_elements(s) from lt",
            "json_array_elements(text)",
        ),
        (
            "select json_object_keys(s) from lt",
            "json_object_keys(text)",
        ),
        (
            "select jsonb_array_length(s) from lt",
            "jsonb_array_length(text)",
        ),
        (
            "select jsonb_extract_path(s, 'a') from lt",
            "jsonb_extract_path(text, unknown)",
        ),
        ("select jsonb_each(s) from lt", "jsonb_each(text)"),
        (
            "select json_array_elements(b) from lt",
            "json_array_elements(jsonb)",
        ),
        (
            "select jsonb_array_elements(j) from lt",
            "jsonb_array_elements(json)",
        ),
        (
            "select jsonb_array_elements(n) from lt",
            "jsonb_array_elements(integer)",
        ),
        (
            "select generate_series(s, 3) from lt",
            "generate_series(text, integer)",
        ),
    ] {
        assert_eq!(
            err_detail(&mut s, sql).0,
            format!("42883 function {call} does not exist"),
            "{sql}"
        );
    }
    for (sql, want) in [
        ("select jsonb_array_elements('[1,2]')", vec!["1", "2"]),
        (
            "select json_array_length(j), jsonb_array_length(b) from lt",
            vec!["2|2"],
        ),
        (
            "select jsonb_array_elements(s::jsonb) from lt",
            vec!["1", "2"],
        ),
        // a subquery's own relation names its own columns
        (
            "select x from lt, lateral (select x from t2, jsonb_array_elements(t2.s) x) q",
            vec!["7", "8"],
        ),
        (
            "select x from lt, lateral (select jsonb_array_elements(s) as x from t2) q",
            vec!["7", "8"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
}

#[test]
fn generate_series_reads_an_untyped_bound_as_the_other() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for (sql, want) in [
        ("select generate_series('1', 3)", vec!["1", "2", "3"]),
        ("select generate_series(1, 5, '2')", vec!["1", "3", "5"]),
        ("select generate_series(1.5, '3')", vec!["1.5", "2.5"]),
        (
            "select * from generate_series('1', 3) g",
            vec!["1", "2", "3"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "select generate_series('1', '3')",
            "42725 function generate_series(unknown, unknown) is not unique",
        ),
        (
            "select generate_series(true, false)",
            "42883 function generate_series(boolean, boolean) does not exist",
        ),
    ] {
        assert_eq!(err_detail(&mut s, sql).0, want, "{sql}");
    }
}
