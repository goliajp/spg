//! 9.2.0 — two shapes pg_dump's own catalog queries use, answered as
//! PostgreSQL 18.6 answers them. A set-returning call in a subquery's
//! FROM reads the outer row (`(SELECT count(*) FROM unnest(a))`), per row,
//! where SPG said the column does not exist. And `regproc` writes a
//! function bare only when the search path finds it, and only it, by that
//! name, so a dump made with an empty search path names `public.f`.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_from_call_in_a_subquery_reads_the_outer_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE ta (id int, a int[])");
    ok(
        &mut s,
        "INSERT INTO ta VALUES (1, ARRAY[1,2]), (2, ARRAY[5]), (3, ARRAY[3,3,3])",
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT id, array(SELECT x * 10 FROM unnest(a) AS t(x)), \
             (SELECT count(*) FROM unnest(a)), \
             (SELECT max(g) FROM generate_series(1, id) g) FROM ta ORDER BY id"
        ),
        ["1|{10,20}|2|1", "2|{50}|1|2", "3|{30,30,30}|3|3"]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT id FROM ta WHERE EXISTS (SELECT 1 FROM unnest(a) u WHERE u = 5)"
        ),
        ["2"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn regproc_names_a_function_the_path_does_not_find_with_its_schema() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE FUNCTION f1() RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
        "CREATE FUNCTION f2(int) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
        "CREATE FUNCTION f2(text) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
        "CREATE FUNCTION s2.f3() RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
        "CREATE FUNCTION s2.f1() RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
    ] {
        ok(&mut s, sql);
    }
    let names = "SELECT string_agg(p.oid::regproc::text, ' ' ORDER BY p.oid) \
                 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                 WHERE n.nspname IN ('public', 's2')";
    assert_eq!(one(&mut s, names), "f1 public.f2 public.f2 s2.f3 s2.f1");
    ok(&mut s, "SET search_path = s2, public");
    assert_eq!(one(&mut s, names), "public.f1 public.f2 public.f2 f3 f1");
    ok(
        &mut s,
        "SELECT pg_catalog.set_config('search_path', '', false)",
    );
    assert_eq!(
        one(
            &mut s,
            &names.replace("FROM pg_proc", "FROM pg_catalog.pg_proc")
        ),
        "public.f1 public.f2 public.f2 s2.f3 s2.f1"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
