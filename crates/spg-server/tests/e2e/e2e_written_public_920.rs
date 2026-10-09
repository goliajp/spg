//! 9.2.0 — a type written `public.t` is public's `t`, even where the
//! search path reaches another `t` first, and a type the search path does
//! not find by its bare name is shown with its schema.
//!
//! With `search_path = a, public` and a `t` in both schemas, `'p'::public.t`
//! was read as `a.t` and refused the label, and `format_type` and
//! `pg_typeof` showed public's `t` as `t` although that name reaches
//! `a.t`. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_written_public_names_public() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA a",
        "CREATE TYPE public.t AS ENUM ('p')",
        "CREATE TYPE a.t AS ENUM ('x')",
        "SET search_path = a, public",
        "CREATE TABLE a.ct (c public.t)",
        "INSERT INTO a.ct VALUES ('p')",
        "CREATE FUNCTION a.g() RETURNS public.t LANGUAGE sql AS $$ SELECT 'p'::public.t $$",
        "CREATE FUNCTION a.h() RETURNS public.t[] LANGUAGE sql AS $$ SELECT '{p}'::public.t[] $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT 'p'::public.t, 'x'::t", "p|x"),
        (
            "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
             WHERE attrelid = 'a.ct'::regclass AND attname = 'c'",
            "public.t",
        ),
        ("SELECT c, pg_typeof(c)::text FROM a.ct", "p|public.t"),
        (
            "SELECT 'x'::a.t, pg_typeof('p'::public.t)::text",
            "x|public.t",
        ),
        ("SELECT pg_typeof('x'::t)::text", "t"),
        ("SELECT g(), pg_typeof(g())::text", "p|public.t"),
        ("SELECT h()::text, pg_typeof(h())::text", "{p}|public.t[]"),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
