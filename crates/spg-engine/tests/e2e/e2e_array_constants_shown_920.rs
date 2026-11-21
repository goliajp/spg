//! 9.2.0 — an array constant in a view or a CHECK is written in its type's
//! output form, its type named as PostgreSQL 18.6 names it: `'{ 1, "2"}'`
//! cast to `int[]` is `'{1,2}'::integer[]`, `'{"x"}'::text[]` is
//! `'{x}'::text[]`, `varchar[]` is `character varying[]`, and a vector's is
//! `'{[1]}'` also where the path qualifies it. SPG wrote the constant as
//! typed, and `::TEXT[]`. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn an_array_constant_is_written_in_its_output_form() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("CREATE EXTENSION vector", ""),
        ("CREATE TABLE al (a int[], b text[])", ""),
        (
            r#"CREATE VIEW alv AS SELECT '{ 1, "2"}'::int[] a, '{"x"}'::text[] b, a = '{1}' c, '{1.50}'::numeric[] d, '{x}'::varchar[] g, '{"[1]"}'::vector[] v FROM al"#,
            "",
        ),
        (
            "SELECT pg_get_viewdef('alv')",
            " SELECT '{1,2}'::integer[] AS a,
    '{x}'::text[] AS b,
    (a = '{1}'::integer[]) AS c,
    '{1.50}'::numeric[] AS d,
    '{x}'::character varying[] AS g,
    '{[1]}'::vector[] AS v
   FROM al;",
        ),
        (
            r#"CREATE TABLE al2 (a int[] CHECK (a <> '{0}'), b text[] CHECK (b <> '{"q"}'))"#,
            "",
        ),
        (
            "SELECT string_agg(pg_get_constraintdef(oid), ';' ORDER BY 1) FROM pg_constraint WHERE conrelid = 'al2'::regclass",
            "CHECK ((a <> '{0}'::integer[]));CHECK ((b <> '{q}'::text[]))",
        ),
        ("SET search_path = ''", ""),
        (
            "SELECT pg_catalog.pg_get_viewdef('public.alv')",
            " SELECT '{1,2}'::integer[] AS a,
    '{x}'::text[] AS b,
    (a = '{1}'::integer[]) AS c,
    '{1.50}'::numeric[] AS d,
    '{x}'::character varying[] AS g,
    '{[1]}'::public.vector[] AS v
   FROM public.al;",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
