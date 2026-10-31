//! 9.2.0 — with `public` off the search path, as `pg_dump` sets it, a
//! deparsed default or CHECK writes `public`'s functions and types with
//! their schema, as on PostgreSQL 18.6 and SPG 9.1.0. The lookup of
//! "is this `public`'s" asked only the search path, which no longer
//! reaches `public` when it leaves it out, so a dump wrote `f(1)` and its
//! restore could not find `f`. And `pg_dump`'s query over `pg_transform`
//! compares its functions with `p.oid`; they were typed as text, so the
//! query was refused and no dump could be taken.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_deparse_off_the_path_writes_publics_schema() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "CREATE FUNCTION f(int) RETURNS int LANGUAGE sql AS 'SELECT $1'",
        "CREATE TYPE mood AS ENUM ('a', 'b')",
        "CREATE DOMAIN pos AS int CHECK (VALUE > 0)",
        "CREATE TABLE d(k int DEFAULT f(1), m mood DEFAULT 'a'::mood, p int DEFAULT 1::pos, \
         j int CHECK (f(j) > 0), q text CHECK (q::mood IS NOT NULL))",
        "CREATE SCHEMA a",
    ] {
        ok(&mut s, sql);
    }
    let defaults = "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef \
                    WHERE adrelid = 'public.d'::regclass ORDER BY adnum";
    let checks = "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
                  WHERE conrelid = 'public.d'::regclass ORDER BY conname";
    // `a, public` in quotes is one schema: public is off the path there too
    for path in ["a", "''", "'a, public'"] {
        ok(&mut s, &format!("SET search_path = {path}"));
        assert_eq!(
            ok(&mut s, defaults),
            ["public.f(1)", "'a'::public.mood", "(1)::public.pos"],
            "{path}"
        );
        assert_eq!(
            ok(&mut s, checks),
            [
                "CHECK ((public.f(j) > 0))",
                "CHECK (((q)::public.mood IS NOT NULL))"
            ],
            "{path}"
        );
    }
    ok(&mut s, "SET search_path = public");
    assert_eq!(ok(&mut s, defaults), ["f(1)", "'a'::mood", "(1)::pos"]);
}

#[test]
fn the_dump_query_over_pg_transform_runs() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(
        &mut s,
        "CREATE FUNCTION f(int) RETURNS int LANGUAGE sql AS 'SELECT $1'",
    );
    for sql in [
        "SELECT count(*) FROM pg_proc p WHERE EXISTS (SELECT 1 FROM pg_transform \
         WHERE pg_transform.oid > 16383 AND (p.oid = pg_transform.trffromsql \
         OR p.oid = pg_transform.trftosql))",
        "SELECT count(*) FROM pg_proc p WHERE EXISTS (SELECT 1 FROM pg_transform \
         WHERE p.oid = trffromsql)",
        "SELECT count(*) FROM pg_transform WHERE 16384::oid = pg_transform.trffromsql",
    ] {
        assert_eq!(ok(&mut s, sql), ["0"], "{sql}");
    }
}
