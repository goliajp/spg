//! 9.2.0 — column defaults as `pg_get_expr` writes them, as PostgreSQL 18.6
//! does: a composite column's `ROW(…)` with each argument as its field's
//! type (`'q'::character varying(3)`, `NULL::date`, `(3)::numeric`); a
//! string cast to a domain first a constant of the base type (`(6)::di`,
//! `('x'::text)::dt`); a domain value an operator or a function takes cast
//! back to its base type (`(((3)::di)::integer + 1)`); and a cast of a cast
//! named `integer`, not `int`, where pg_dump's empty path rewrites the
//! text. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn defaults(e: &mut Engine, table: &str) -> String {
    run(
        e,
        &format!(
            "SELECT string_agg(pg_get_expr(adbin, adrelid), E'\\n' ORDER BY adnum) \
             FROM pg_attrdef WHERE adrelid = '{table}'::regclass"
        ),
    )
}

#[test]
fn a_row_default_takes_its_fields_types() {
    let mut e = Engine::new();
    run(
        &mut e,
        "CREATE TYPE c3 AS (a int, b varchar(3), c date, d numeric)",
    );
    run(
        &mut e,
        "CREATE TABLE q1 (r c3 DEFAULT ROW(1, 'q', '2026-01-01', NULL), \
         r2 c3 DEFAULT ROW(NULL, NULL, NULL, 1.5), r3 c3 DEFAULT (2, 'z', NULL, 3))",
    );
    assert_eq!(
        defaults(&mut e, "q1"),
        "ROW(1, 'q'::character varying(3), '2026-01-01'::date, NULL::numeric)\n\
         ROW(NULL::integer, NULL::character varying(3), NULL::date, 1.5)\n\
         ROW(2, 'z'::character varying(3), NULL::date, (3)::numeric)"
    );
    run(
        &mut e,
        "CREATE TYPE c4 AS (a char(3), b numeric(5,2), c bigint, d boolean, e int, f text, g numeric)",
    );
    run(
        &mut e,
        "CREATE TABLE q4 (r c4 DEFAULT ROW('x', 1.5, 2, 'true', -1, upper('a'), 2.5), \
         r2 c4 DEFAULT ROW(NULL, 3, 2147483648, true, '7', 'z', 1))",
    );
    assert_eq!(
        defaults(&mut e, "q4"),
        "ROW('x'::character(3), 1.5::numeric(5,2), (2)::bigint, true, '-1'::integer, upper('a'::text), 2.5)\n\
         ROW(NULL::character(3), (3)::numeric(5,2), '2147483648'::bigint, true, 7, 'z'::text, (1)::numeric)"
    );
}

#[test]
fn a_domain_in_a_default_is_written_through_its_base_type() {
    let mut e = Engine::new();
    for sql in [
        "CREATE DOMAIN di AS int",
        "CREATE DOMAIN dt AS text",
        "CREATE DOMAIN dn AS numeric(5,2)",
        "CREATE TABLE w (a di DEFAULT '6'::di, b dt DEFAULT 'x'::dt, c dn DEFAULT '1.5'::dn, \
         d int DEFAULT 3::di + 1, e int DEFAULT 2 * 3::di, f text DEFAULT 'x'::dt || 'y', \
         g int DEFAULT abs(3::di), h di DEFAULT 5)",
        "CREATE FUNCTION f(x int) RETURNS int LANGUAGE sql AS 'select x'",
        "CREATE TABLE w2 (a int DEFAULT f('5'::text::integer))",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    assert_eq!(
        defaults(&mut e, "w"),
        "(6)::di\n('x'::text)::dt\n(1.5)::dn\n(((3)::di)::integer + 1)\n(2 * ((3)::di)::integer)\n\
         ((('x'::text)::dt)::text || 'y'::text)\nabs(((3)::di)::integer)\n5"
    );
    // pg_dump's empty path qualifies the domains and keeps the type names
    assert_eq!(run(&mut e, "SET search_path = ''"), "");
    assert_eq!(
        defaults(&mut e, "public.w"),
        "(6)::public.di\n('x'::text)::public.dt\n(1.5)::public.dn\n(((3)::public.di)::integer + 1)\n\
         (2 * ((3)::public.di)::integer)\n((('x'::text)::public.dt)::text || 'y'::text)\n\
         abs(((3)::public.di)::integer)\n5"
    );
    assert_eq!(
        defaults(&mut e, "public.w2"),
        "public.f(('5'::text)::integer)"
    );
    // a domain of another schema, its name shortened when the path reaches it
    for sql in [
        "SET search_path = public",
        "CREATE SCHEMA s",
        "CREATE DOMAIN s.dm AS int",
        "CREATE TABLE q3 (y int DEFAULT 3::s.dm + 1)",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    assert_eq!(defaults(&mut e, "q3"), "(((3)::s.dm)::integer + 1)");
    assert_eq!(run(&mut e, "SET search_path = s, public"), "");
    assert_eq!(defaults(&mut e, "public.q3"), "(((3)::dm)::integer + 1)");
}
