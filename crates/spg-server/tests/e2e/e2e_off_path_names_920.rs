//! 9.2.0 — a bare name reaches a relation only through the search path.
//!
//! A view or sequence in a schema off the path was found by its bare name
//! anyway: `SELECT * FROM w`, `nextval('q')` and `'w'::regclass` answered
//! from `s2`, and creating a materialized view or type of that name in
//! `public` was refused as shadowing it. A CTE named like a table in two
//! schemas on the path read both. Expected values are PostgreSQL 18.6's
//! for the same statements.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_bare_name_does_not_reach_a_schema_off_the_path() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE VIEW s2.w AS SELECT 1 AS a",
        "CREATE SEQUENCE s2.q",
        "CREATE TEMP TABLE tt (a int)",
        "CREATE TEMP VIEW tv AS SELECT 1 AS a",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT * FROM w", "42P01 relation \"w\" does not exist"),
        ("SELECT nextval('q')", "42P01 relation \"q\" does not exist"),
        (
            "SELECT 'w'::regclass",
            "42P01 relation \"w\" does not exist",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    for sql in [
        "CREATE MATERIALIZED VIEW w AS SELECT 2 AS a",
        "CREATE TYPE q AS ENUM ('x')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT * FROM w", "2"),
        ("SELECT 'w'::regclass, 's2.w'::regclass", "w|s2.w"),
        ("SELECT to_regclass('q') IS NULL", "t"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "SET search_path TO s2, public");
    for (sql, want) in [
        ("SELECT * FROM w", "1"),
        ("SELECT nextval('q')", "1"),
        (
            "SELECT 'w'::regclass, 'q'::regclass, 'public.w'::regclass",
            "w|q|public.w",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    // a CTE hides every namesake the path reaches, not only the first
    for sql in [
        "CREATE TABLE s2.x (a int)",
        "INSERT INTO s2.x VALUES (10)",
        "CREATE TABLE public.x (a int)",
        "INSERT INTO public.x VALUES (20)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("WITH x AS (SELECT 5 AS a) SELECT * FROM x", "5"),
        ("SELECT * FROM x", "10"),
        ("WITH w AS (SELECT 6 AS a) SELECT * FROM w", "6"),
        ("WITH q AS (SELECT 3 AS a) SELECT * FROM q", "3"),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    // the first schema on the path wins over `public`, for a view and a
    // sequence as for a table
    for sql in [
        "CREATE VIEW s2.v2 AS SELECT 's2' AS a",
        "CREATE VIEW public.v2 AS SELECT 'public' AS a",
        "CREATE SEQUENCE s2.q2 START 100",
        "CREATE SEQUENCE public.q2",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT * FROM v2"), "s2");
    for (sql, want) in [
        ("SELECT nextval('q2')", "100"),
        ("SELECT nextval('q2')", "101"),
        ("SELECT currval('s2.q2')", "101"),
        ("SELECT nextval('public.q2')", "1"),
        ("SELECT * FROM public.v2", "public"),
        ("SELECT v2.a FROM v2", "s2"),
        ("SELECT 'tv'::regclass", "tv"),
        ("WITH tt AS (SELECT 7 AS a) SELECT * FROM tt", "7"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for sql in [
        "CREATE SEQUENCE s2.q3 START 100",
        "CREATE SEQUENCE public.q3",
        "CREATE VIEW s2.v3 AS SELECT 3 AS a",
        "ALTER SEQUENCE public.q3 RESTART WITH 50",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT nextval('public.q3')"), "50");
    assert_eq!(one(&mut s, "SELECT nextval('q3')"), "100");
    assert_eq!(
        err(&mut s, "SELECT * FROM public.v3"),
        "42P01 relation \"public.v3\" does not exist"
    );
    ok(&mut s, "SET search_path TO s2");
    let sql = "WITH x AS (SELECT 5 AS a) SELECT * FROM x";
    assert_eq!(one(&mut s, sql), "5");
    assert_eq!(one(&mut s, "SELECT 'tt'::regclass"), "tt");
    child.kill().unwrap();
    child.wait().unwrap();
}
