//! Where a `RETURN` or `BEGIN ATOMIC` body's refused call is pointed at: at
//! that call, whatever other calls of the name the statement holds. Every
//! statement was run on PostgreSQL 18.6; its answers are the expectations.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

pub(super) fn made() -> (crate::common::ChildGuard, std::net::TcpStream) {
    let (child, mut s) = start(&unique_dir());
    for sql in [
        "CREATE TYPE mood AS ENUM ('a')",
        "CREATE FUNCTION p(b bool) RETURNS bool LANGUAGE sql RETURN b",
        "CREATE TABLE t (n text, a int, b int)",
        "CREATE TABLE u (k int)",
    ] {
        ok(&mut s, sql);
    }
    (crate::common::ChildGuard(child), s)
}

// (statement, the call refused, as the message shows it, its position)
const CASES: &[(&str, &str, &str, usize)] = &[
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length('x'); SELECT length(n); END",
        "length(n)",
        "length(integer)",
        91,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN length('x') + (SELECT length(n))",
        "length(n)",
        "length(integer)",
        80,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN (SELECT length('x')) + length(n)",
        "length(n)",
        "length(integer)",
        81,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN length('x') + length(n)",
        "length(n)",
        "length(integer)",
        72,
    ),
    (
        "CREATE FUNCTION lpad(n int, w text DEFAULT lpad('x', 2)) RETURNS text LANGUAGE sql RETURN lpad(n, 20)",
        "lpad(n, 20)",
        "lpad(integer, integer)",
        91,
    ),
    (
        "CREATE FUNCTION lpad(n int, w int) RETURNS text LANGUAGE sql BEGIN ATOMIC SELECT lpad('x', 2); SELECT lpad(n, 20); END",
        "lpad(n, 20)",
        "lpad(integer, integer)",
        103,
    ),
    (
        "CREATE FUNCTION f(n int, w int DEFAULT length('x')) RETURNS int LANGUAGE sql RETURN length(n)",
        "length(n)",
        "length(integer)",
        85,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length('a'); SELECT length('b'); SELECT length(n); END",
        "length(n)",
        "length(integer)",
        111,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT (SELECT length('a')); SELECT length('b') + (SELECT length(n)); END",
        "length(n)",
        "length(integer)",
        122,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN length('x') + length($1)",
        "length($1)",
        "length(integer)",
        72,
    ),
    (
        "CREATE FUNCTION lpad(n int, w text DEFAULT lpad('x', 2)) RETURNS text LANGUAGE sql BEGIN ATOMIC SELECT lpad('y', 3); SELECT lpad(n, 20); END",
        "lpad(n, 20)",
        "lpad(integer, integer)",
        125,
    ),
    (
        "CREATE FUNCTION f(n int, m int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length(n) FROM t; SELECT length(m); END",
        "length(m)",
        "length(integer)",
        103,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length(n) FROM t; SELECT length(n); END",
        "length(n)",
        "length(integer)",
        96,
    ),
    (
        "CREATE FUNCTION g(n int) RETURNS bool LANGUAGE sql BEGIN ATOMIC SELECT p(true); SELECT p(n); END",
        "p(n)",
        "p(integer)",
        88,
    ),
    (
        "CREATE FUNCTION g(n int) RETURNS bool LANGUAGE sql RETURN p(true) AND (SELECT p(n))",
        "p(n)",
        "p(integer)",
        79,
    ),
    (
        "CREATE FUNCTION g(n int) RETURNS bool LANGUAGE sql RETURN p(true) AND p(n)",
        "p(n)",
        "p(integer)",
        71,
    ),
    (
        "CREATE FUNCTION p(n int) RETURNS bool LANGUAGE sql RETURN p(true) AND p(n)",
        "p(n)",
        "p(integer)",
        71,
    ),
    (
        "CREATE FUNCTION g2(a mood) RETURNS bool LANGUAGE sql RETURN p(true) AND p(a)",
        "p(a)",
        "p(mood)",
        73,
    ),
    (
        "CREATE FUNCTION g() RETURNS bool LANGUAGE sql RETURN p(true) AND p('a'::mood)",
        "p('a'::mood)",
        "p(mood)",
        66,
    ),
    (
        "CREATE FUNCTION g() RETURNS bool LANGUAGE sql BEGIN ATOMIC SELECT p(true) AND p(a) FROM t; END",
        "p(a)",
        "p(integer)",
        79,
    ),
    (
        "CREATE FUNCTION g() RETURNS bool LANGUAGE sql BEGIN ATOMIC SELECT p(true); SELECT p(false) AND p(a) FROM t; END",
        "p(a)",
        "p(integer)",
        96,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN length('x') + length(f.n)",
        "length(f.n)",
        "length(integer)",
        72,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length('x'); SELECT length('y') + (SELECT length(f.n)); END",
        "length(f.n)",
        "length(integer)",
        113,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN length(n) + (SELECT length(n))",
        "length(n)",
        "length(integer)",
        58,
    ),
    (
        "CREATE FUNCTION h(n int) RETURNS text LANGUAGE sql RETURN upper('x') || upper(now())",
        "upper(now())",
        "upper(timestamp with time zone)",
        73,
    ),
    (
        "CREATE OR REPLACE FUNCTION bs.lpad(n int, w int) RETURNS text LANGUAGE sql BEGIN ATOMIC SELECT lpad('x', 2); SELECT lpad('y', 3) || (SELECT lpad(n, 20)); END",
        "lpad(n, 20)",
        "lpad(integer, integer)",
        141,
    ),
    (
        "CREATE PROCEDURE lpad(n int, w int) LANGUAGE sql BEGIN ATOMIC SELECT lpad('x', 2); SELECT lpad(n, 20); END",
        "lpad(n, 20)",
        "lpad(integer, integer)",
        91,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length('x');; SELECT length(n); END",
        "length(n)",
        "length(integer)",
        92,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT CASE WHEN n > 0 THEN length('x') END; SELECT length(n); END",
        "length(n)",
        "length(integer)",
        116,
    ),
    // `$1` is the text input; the call over it is legal
    (
        "CREATE FUNCTION f(OUT o int, a text) LANGUAGE sql RETURN length($1) + length(7)",
        "length(7)",
        "length(integer)",
        71,
    ),
];

#[test]
fn a_body_call_is_refused_where_postgres_points() {
    let (_guard, mut s) = made();
    ok(&mut s, "CREATE SCHEMA bs");
    for (sql, call, shown, p) in CASES {
        assert!(sql[p - 1..].starts_with(call), "{sql}: no {call} at {p}");
        let (code, message, got) = refused(&mut s, sql);
        let gone = format!("function {shown} does not exist");
        assert_eq!((code, message), ("42883".to_string(), gone), "{sql}");
        assert_eq!(got, Some(p.to_string()), "{sql}");
    }
    assert_eq!(CASES.len(), 30);
}

#[test]
fn a_body_call_the_statement_does_not_show_has_no_position() {
    let (_guard, mut s) = made();
    // PostgreSQL answers 70, 88 and 69, inside the string, then 79 and 67
    for (sql, shown) in [
        (
            "CREATE FUNCTION g3(length int) RETURNS int LANGUAGE sql AS $$ SELECT length(7) $$",
            "length(integer)",
        ),
        (
            "CREATE FUNCTION g4(w text DEFAULT lpad('x', 2)) RETURNS text LANGUAGE sql AS $$ SELECT lpad(5, 20) $$",
            "lpad(integer, integer)",
        ),
        (
            "CREATE FUNCTION other(n int) RETURNS text LANGUAGE sql AS $$ SELECT lpad(n, 20) $$",
            "lpad(integer, integer)",
        ),
        (
            "CREATE FUNCTION g(n int) RETURNS bool LANGUAGE sql RETURN p(true) AND (SELECT p(a) FROM t LIMIT 1)",
            "p(integer)",
        ),
        (
            "CREATE FUNCTION g(n int) RETURNS bool LANGUAGE sql RETURN (SELECT p(n) FROM u LIMIT 1)",
            "p(integer)",
        ),
    ] {
        let (code, message, got) = refused(&mut s, sql);
        let gone = format!("function {shown} does not exist");
        assert_eq!((code, message), ("42883".to_string(), gone), "{sql}");
        assert_eq!(got, None, "{sql}");
    }
}
