//! 9.2.0 — a subquery in the arguments of a FROM-position function call.
//!
//! `SELECT * FROM generate_series(1, (SELECT 3))` and every sibling
//! spelling (a table function, `unnest`, the `json_each` family,
//! `JSON_TABLE`, `ROWS FROM`) raised "subquery reached row eval": the
//! check for subqueries to evaluate first never looked at FROM.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn from_call_arguments_may_hold_subqueries() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE ta (a int)");
    ok(&mut s, "GRANT UPDATE ON ta TO PUBLIC");
    for (sql, want) in [
        (
            "SELECT privilege_type FROM aclexplode((SELECT relacl FROM pg_class \
             WHERE relname = 'ta')) WHERE grantee = 0",
            &["UPDATE"][..],
        ),
        (
            "SELECT * FROM generate_series(1, (SELECT 3))",
            &["1", "2", "3"],
        ),
        ("SELECT * FROM unnest((SELECT ARRAY[1,2]))", &["1", "2"]),
        (
            "SELECT * FROM jsonb_each((SELECT '{\"a\":1}'::jsonb))",
            &["a|1"],
        ),
        (
            "SELECT * FROM jsonb_each_text((SELECT '{\"b\":2}'::jsonb))",
            &["b|2"],
        ),
        (
            "SELECT * FROM pg_options_to_table((SELECT ARRAY['fillfactor=70']))",
            &["fillfactor|70"],
        ),
        (
            "SELECT * FROM JSON_TABLE((SELECT '[{\"a\":1}]'::jsonb), '$[*]' \
             COLUMNS (a int PATH '$.a')) jt",
            &["1"],
        ),
        (
            "SELECT * FROM ROWS FROM (generate_series(1, (SELECT 2)), \
             unnest((SELECT ARRAY['x','y'])))",
            &["1|x", "2|y"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
