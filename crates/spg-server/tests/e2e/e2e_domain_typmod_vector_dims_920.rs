//! 9.2.0 — a cast to a domain over a type with a length or precision
//! applies it, a cast to `vector(n)` checks the dimension count, and a cast
//! to an array type is pointed at.
//!
//! `'abcd'::d3` over `varchar(3)` kept all four characters and `3.14159`
//! cast to a domain over `numeric(4,1)` kept its digits, where PostgreSQL
//! 18.6 truncates and rounds as a cast to the base type does;
//! `'[1,2,3]'::vector(3)` was a syntax error and a vector column's
//! dimension error was SPG's own words. Expected values are PostgreSQL
//! 18.6's, and pgvector 0.8's on PostgreSQL 18 for the vector ones.

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_qualified_builtin_type_names_920::caret;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_cast_to_a_domain_applies_its_base_type_s_length() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE DOMAIN d3 AS varchar(3)",
        "CREATE DOMAIN dc AS char(3)",
        "CREATE DOMAIN dn AS numeric(4,1)",
        "CREATE TABLE td3 (x d3)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT 'abcd'::d3", "abc"),
        ("SELECT CAST('abcd' AS d3)", "abc"),
        ("SELECT 'abcd'::dc", "abc"),
        ("SELECT 'ab'::dc || '|'", "ab|"),
        ("SELECT 3.14159::dn", "3.1"),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    // an assignment refuses rather than truncates
    assert_eq!(
        err(&mut s, "INSERT INTO td3 VALUES ('abcd')"),
        "22001 value too long for type character varying(3)"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_cast_to_vector_n_checks_the_dimensions() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        ("SELECT '[1,2,3]'::vector(3)", "[1,2,3]"),
        ("SELECT CAST('[1,2]' AS vector(2))", "[1,2]"),
        ("SELECT '[1,2,3]'::public.vector(3)", "[1,2,3]"),
        ("SELECT pg_typeof('[1,2,3]'::vector(3))", "vector"),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    assert_eq!(
        err(&mut s, "SELECT '[1,2]'::vector(3)"),
        "22000 expected 3 dimensions, not 2"
    );
    ok(&mut s, "CREATE TABLE tv3 (v vector(3))");
    assert_eq!(
        err(&mut s, "INSERT INTO tv3 VALUES ('[1,2]')"),
        "22000 expected 3 dimensions, not 2"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_refused_cast_to_an_array_is_pointed_at() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "SELECT 1::int4[]",
        "SELECT 1::integer[]",
        "SELECT 1::pg_catalog.int4[]",
    ] {
        assert_eq!(
            err(&mut s, sql),
            "42846 cannot cast type integer to integer[]",
            "{sql}"
        );
        assert_eq!(caret(&mut s, sql).as_deref(), Some("9"), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
