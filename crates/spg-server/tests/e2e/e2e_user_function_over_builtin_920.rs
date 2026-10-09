//! 9.2.0 — a user function whose name is also a built-in's is called when
//! the call resolves to it, as PostgreSQL 18.6 resolves calls.
//!
//! A user overload the built-ins do not have (`length(text, integer)`,
//! `abs(text)`) was refused as a function that does not exist, and a user
//! function of a built-in's own signature in a schema the search path
//! lists before `pg_catalog` never ran: the built-in always did, `now()`
//! included. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_user_function_wins_where_postgres_picks_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION length(text, integer) RETURNS integer LANGUAGE sql AS $$ SELECT 7 $$",
        "CREATE FUNCTION abs(text) RETURNS text LANGUAGE sql AS $$ SELECT 'mine' $$",
        "CREATE FUNCTION concat(text, text) RETURNS text LANGUAGE sql AS $$ SELECT 'mine' $$",
        "CREATE FUNCTION num_nulls(integer) RETURNS integer LANGUAGE sql AS $$ SELECT 42 $$",
        "CREATE SCHEMA a",
        "CREATE FUNCTION a.lower(text) RETURNS text LANGUAGE sql AS $$ SELECT 'mine' $$",
        "CREATE FUNCTION a.abs(bigint) RETURNS bigint LANGUAGE sql AS $$ SELECT 42 $$",
        "CREATE FUNCTION a.upper(varchar) RETURNS text LANGUAGE sql AS $$ SELECT 'mine' $$",
        "CREATE FUNCTION a.now() RETURNS text LANGUAGE sql AS $$ SELECT 'mine' $$",
        "CREATE TABLE a.t (i int, b bigint, s text)",
        "INSERT INTO a.t VALUES (-3, -4, 'X')",
    ] {
        ok(&mut s, sql);
    }
    let path = |s: &mut _, p: &str| {
        ok(s, &format!("SET search_path = {p}"));
    };
    for (sql, want) in [
        ("SELECT length('ab'), length('ab', 1)", "2|7"),
        ("SELECT abs('x'::text), abs(-2)", "mine|2"),
        ("SELECT lower('X'), a.lower('X')", "x|mine"),
        // a built-in's VARIADIC "any" fits no call exactly
        ("SELECT concat('a', 'b'), concat('a', 'b', 'c')", "mine|abc"),
        ("SELECT num_nulls(1), num_nulls(NULL::int)", "42|42"),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    path(&mut s, "a, pg_catalog, public");
    for (sql, want) in [
        ("SELECT lower('X'), pg_catalog.lower('X')", "mine|x"),
        ("SELECT abs(-1), abs(-1::bigint), abs(-1.5)", "1|42|1.5"),
        ("SELECT abs(i), abs(b) FROM a.t", "3|42"),
        ("SELECT upper('x'), upper('x'::text)", "X|X"),
        ("SELECT now(), pg_catalog.now() IS NOT NULL", "mine|t"),
        // a filter's calls are compiled, the user's must not be
        ("SELECT count(*) FROM a.t WHERE lower(s) = 'mine'", "1"),
        (
            "SELECT count(*) FROM a.t WHERE pg_catalog.lower(s) = 'x'",
            "1",
        ),
        (
            "SELECT CASE WHEN pg_catalog.lower(s) = 'x' THEN 1 ELSE 0 END FROM a.t",
            "1",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    ok(&mut s, "BEGIN");
    ok(&mut s, "SELECT pg_sleep(0.05)");
    assert_eq!(
        ok(&mut s, "SELECT pg_catalog.now() = transaction_timestamp()"),
        ["t"]
    );
    ok(&mut s, "COMMIT");
    path(&mut s, "pg_catalog, a, public");
    assert_eq!(ok(&mut s, "SELECT lower('X'), abs(-1::bigint)"), ["x|1"]);
    child.kill().unwrap();
    child.wait().unwrap();
}
