//! 9.2.0 — an untyped literal passed to one of hstore's functions where
//! it takes an hstore is read as one, as PostgreSQL 18.6 does:
//! `akeys('a=>1')` is `{a}`, and `select * from each('a=>1')` lists the
//! pair. SPG resolved such a literal by the static `pg_proc` types, where
//! an extension's type has no oid, and refused every call, `each` reading
//! the literal as JSON.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn an_untyped_literal_is_read_as_the_hstore_a_function_takes() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    // without the extension there is no such function to take it
    err_detail(&mut s, "select * from each('a=>1')");
    ok(&mut s, "create extension hstore");
    for (sql, want) in [
        ("select akeys('a=>1, b=>2')", vec!["{a,b}"]),
        ("select avals('a=>1')", vec!["{1}"]),
        ("select hstore_to_matrix('a=>1')", vec!["{{a,1}}"]),
        ("select hstore_to_json_loose('a=>1')", vec!["{\"a\": 1}"]),
        (
            "select exist('a=>1', 'a'), defined('a=>1', 'a')",
            vec!["t|t"],
        ),
        ("select delete('a=>1, b=>2', 'a')", vec!["\"b\"=>\"2\""]),
        (
            "select slice('a=>1, b=>2', array['a'])",
            vec!["\"a\"=>\"1\""],
        ),
        ("select skeys('a=>1, b=>2')", vec!["a", "b"]),
        ("select * from each('a=>1')", vec!["a|1"]),
        ("select * from svals('a=>1')", vec!["1"]),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in [
        ("select akeys('a=>1'::text)", "akeys(text)"),
        ("select exist('a=>1'::text, 'a')", "exist(text, unknown)"),
    ] {
        assert_eq!(
            err_detail(&mut s, sql).0,
            format!("42883 function {want} does not exist"),
            "{sql}"
        );
    }
}
