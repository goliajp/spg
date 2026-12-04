//! 9.2.0 — a call to a function with a scalar and a `RETURNS SETOF`
//! overload is judged by the overload PostgreSQL 18.6 chooses: over a
//! derived column the typing rules cannot type it chooses none, and a
//! subquery written in an `UPDATE … FROM` or a `DELETE … USING` is not the
//! one a source column is read through.

use crate::common;
use crate::e2e_pg_extended::open;
use crate::e2e_table_locks_920::{ok, q, spawn, unique_dir};

/// A server with `f(int)` scalar and `f(text)` a set, run `cases`, each
/// a statement and the rows it answers or, `Err`, its error.
fn over_overloads(cases: &[(&str, Result<&[&str], &str>)]) {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = open(&addr);
    for sql in [
        "CREATE FUNCTION f(int) RETURNS int LANGUAGE sql AS $$ SELECT $1 $$",
        "CREATE FUNCTION f(text) RETURNS SETOF int LANGUAGE sql AS \
         $$ SELECT 1 UNION ALL SELECT 2 $$",
        "CREATE TABLE ti (id int, n int, t text)",
        "INSERT INTO ti VALUES (1, 5, 'a')",
        "CREATE TABLE tt (id int, t text, n int)",
        "INSERT INTO tt VALUES (1, 'b', 7)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in cases {
        let want = want.map(|r| r.iter().map(|v| v.to_string()).collect::<Vec<_>>());
        let want = want
            .map_err(|clause| format!("0A000 set-returning functions are not allowed in {clause}"));
        assert_eq!(q(&mut s, sql), want, "{sql}");
    }
}

/// A derived column the typing rules cannot type (a LATERAL subquery's
/// read of the items before it, a call they do not know) chooses no
/// overload, so it is not refused as the set one; PostgreSQL 18.6 types
/// it an integer and calls the scalar one. One typed text still is.
#[test]
fn an_untyped_derived_column_chooses_no_set() {
    over_overloads(&[
        (
            "SELECT * FROM ti, LATERAL (SELECT ti.n AS v) s WHERE f(s.v) > 0",
            Ok(&["1|5|a|5"]),
        ),
        (
            "SELECT * FROM ti, LATERAL (SELECT n AS v) s WHERE f(v) > 0",
            Ok(&["1|5|a|5"]),
        ),
        (
            "SELECT * FROM (SELECT num_nonnulls(1) AS v) s WHERE f(v) > 0",
            Ok(&["1"]),
        ),
        (
            "WITH c AS (SELECT num_nonnulls(1) AS v) SELECT * FROM c WHERE f(v) > 0",
            Ok(&["1"]),
        ),
        (
            "UPDATE ti SET n = 6 FROM tt, LATERAL (SELECT tt.n AS v) s \
             WHERE ti.id = tt.id RETURNING f(s.v)",
            Ok(&["7"]),
        ),
        (
            "UPDATE ti SET n = f(s.v) FROM (SELECT num_nonnulls(1) AS v) s RETURNING n",
            Ok(&["1"]),
        ),
        (
            "SELECT * FROM ti, LATERAL (SELECT ti.t AS v) s WHERE f(s.v) > 0",
            Err("WHERE"),
        ),
        (
            "SELECT * FROM (SELECT (SELECT t FROM ti LIMIT 1) v) s WHERE f(v) > 0",
            Err("WHERE"),
        ),
    ]);
}

/// A subquery written in an `UPDATE … FROM` or a `DELETE … USING` keeps
/// its own target list, where PostgreSQL 18.6 allows a set-returning
/// call, though it reads like the one a source column is read through.
#[test]
fn a_written_subquery_over_a_source_may_return_a_set() {
    over_overloads(&[
        (
            "UPDATE ti SET n = (SELECT f(tt.t) FROM tt LIMIT 1) FROM tt",
            Ok(&[]),
        ),
        ("SELECT n FROM ti", Ok(&["1"])),
        (
            "UPDATE ti SET n = 5 FROM tt WHERE ti.id = tt.id \
             RETURNING (SELECT f(tt.t) FROM tt LIMIT 1)",
            Ok(&["1"]),
        ),
        (
            "UPDATE ti SET n = 5 FROM tt RETURNING (SELECT f(tt.t) FROM tt LIMIT 1)",
            Ok(&["1"]),
        ),
        (
            "DELETE FROM ti USING tt WHERE ti.id = tt.id \
             RETURNING (SELECT f(tt.t) FROM tt LIMIT 1)",
            Ok(&["1"]),
        ),
        ("INSERT INTO ti VALUES (1, 5, 'a')", Ok(&[])),
        (
            "DELETE FROM ti USING tt RETURNING f(tt.t)",
            Err("RETURNING"),
        ),
        (
            "DELETE FROM ti USING tt RETURNING (SELECT f(tt.t) FROM tt LIMIT 1)",
            Ok(&["1"]),
        ),
        ("UPDATE ti SET n = f(tt.t) FROM tt", Err("UPDATE")),
    ]);
}
