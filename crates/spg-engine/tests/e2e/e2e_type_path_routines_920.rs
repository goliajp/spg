//! 9.2.0 — a built-in type name in a PL/pgSQL body, a DO block, a writing
//! `LANGUAGE sql` body or a routine with its own `SET search_path` is read
//! under the path the body runs on, where a table `s.int4range` comes
//! before `pg_catalog`; a SQL-standard body (`RETURN`, `BEGIN ATOMIC`) is
//! bound when it is created. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn all(e: &mut Engine, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(run(e, sql), *want, "{sql}");
    }
}

fn shadowing_schema() -> Engine {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s", ""),
            ("CREATE TABLE s.int4range (a int)", ""),
            ("CREATE TABLE public.log (a int)", ""),
        ],
    );
    e
}

#[test]
fn a_routine_body_reads_a_shadowed_built_in_on_the_path_it_runs_on() {
    let mut e = shadowing_schema();
    all(
        &mut e,
        &[
            (
                "CREATE FUNCTION public.f() RETURNS text LANGUAGE sql \
                 SET search_path = s, pg_catalog AS \
                 $$SELECT pg_typeof('(1)'::int4range)::text$$",
                "",
            ),
            ("SELECT public.f()", "int4range"),
            (
                "CREATE FUNCTION public.ps() RETURNS text LANGUAGE plpgsql \
                 SET search_path = s, pg_catalog AS \
                 $$BEGIN RETURN pg_typeof('(1)'::int4range)::text; END$$",
                "",
            ),
            ("SELECT public.ps()", "int4range"),
            (
                "CREATE FUNCTION public.p() RETURNS text LANGUAGE plpgsql AS \
                 $$BEGIN RETURN pg_typeof('(1)'::int4range)::text; END$$",
                "",
            ),
            (
                "CREATE FUNCTION public.p2() RETURNS text LANGUAGE plpgsql AS \
                 $$DECLARE x text; BEGIN x := pg_typeof('(1)'::int4range)::text; RETURN x; END$$",
                "",
            ),
            ("SET search_path = s, pg_catalog", ""),
            ("SELECT public.p()", "int4range"),
            ("SELECT public.p2()", "int4range"),
            (
                "DO $$BEGIN RAISE EXCEPTION '%', pg_typeof('(1)'::int4range); END$$",
                "ERROR:  P0001: int4range",
            ),
            (
                "CREATE FUNCTION public.w() RETURNS text LANGUAGE sql AS \
                 $$INSERT INTO public.log VALUES (1); SELECT pg_typeof('(1)'::int4range)::text$$",
                "",
            ),
            ("SELECT public.w()", "int4range"),
            ("SELECT count(*) FROM public.log", "1"),
        ],
    );
}

#[test]
fn a_standard_body_keeps_the_types_its_create_read() {
    let mut e = shadowing_schema();
    all(
        &mut e,
        &[
            ("SET search_path = s, pg_catalog", ""),
            (
                "CREATE FUNCTION public.ba() RETURNS text LANGUAGE sql \
                 RETURN pg_typeof('(1)'::int4range)::text",
                "",
            ),
            (
                "CREATE FUNCTION public.bb() RETURNS text LANGUAGE sql \
                 BEGIN ATOMIC SELECT pg_typeof('(1)'::int4range)::text; END",
                "",
            ),
            ("SET search_path = pg_catalog, s", ""),
            ("SELECT public.ba()", "s.int4range"),
            ("SELECT public.bb()", "s.int4range"),
            ("RESET search_path", ""),
            (
                "CREATE FUNCTION public.rb() RETURNS text LANGUAGE sql \
                 RETURN pg_typeof('[1,2)'::int4range)::text",
                "",
            ),
            ("SET search_path = s, pg_catalog", ""),
            ("SELECT public.rb()", "pg_catalog.int4range"),
            ("RESET search_path", ""),
            ("CREATE TEMP TABLE int4range (a int)", ""),
            ("SELECT public.rb()", "pg_catalog.int4range"),
        ],
    );
}

#[test]
fn a_view_default_check_and_generated_column_keep_the_types_their_create_read() {
    let mut e = shadowing_schema();
    all(
        &mut e,
        &[
            ("SET search_path = s, pg_catalog", ""),
            (
                "CREATE VIEW public.v AS SELECT pg_typeof('(1)'::int4range)::text AS t",
                "",
            ),
            (
                "CREATE TABLE public.d (id int, \
                 x text DEFAULT pg_typeof('(1)'::int4range)::text, \
                 y text CHECK (pg_typeof('(1)'::int4range)::text <> 'zz'))",
                "",
            ),
            (
                "CREATE TABLE public.g1 (id int, \
                 g int GENERATED ALWAYS AS ((ROW(id)::int4range).a) STORED)",
                "",
            ),
            ("SET search_path = pg_catalog, s", ""),
            ("SELECT * FROM public.v", "s.int4range"),
            ("INSERT INTO public.d (id, y) VALUES (1, 'a')", ""),
            ("SELECT id, x, y FROM public.d", "1|s.int4range|a"),
            ("INSERT INTO public.g1 (id) VALUES (5)", ""),
            ("RESET search_path", ""),
            ("INSERT INTO public.g1 (id) VALUES (6)", ""),
            ("SELECT * FROM public.v", "s.int4range"),
            ("SELECT id, g FROM public.g1 ORDER BY id", "5|5\n6|6"),
        ],
    );
}

#[test]
fn a_standard_body_keeps_a_shadowing_domain_its_create_read() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s", ""),
            ("CREATE DOMAIN s.int4range AS int", ""),
            ("CREATE DOMAIN s.\"float\" AS text", ""),
            ("SET search_path = s, pg_catalog", ""),
            (
                "CREATE FUNCTION public.fa() RETURNS text LANGUAGE sql \
                 RETURN pg_typeof('1'::\"float\")::text",
                "",
            ),
            (
                "CREATE FUNCTION public.fb() RETURNS text LANGUAGE sql \
                 BEGIN ATOMIC SELECT pg_typeof('1'::\"float\")::text; END",
                "",
            ),
            ("SELECT public.fa(), public.fb()", "\"float\"|\"float\""),
            (
                "CREATE FUNCTION public.ba() RETURNS text LANGUAGE sql \
                 RETURN pg_typeof(1::int4range)::text",
                "",
            ),
            (
                "CREATE FUNCTION public.bb() RETURNS text LANGUAGE sql \
                 BEGIN ATOMIC SELECT pg_typeof(1::int4range)::text; END",
                "",
            ),
            ("SELECT public.ba(), public.bb()", "int4range|int4range"),
            ("RESET search_path", ""),
            ("SELECT public.ba(), public.bb()", "s.int4range|s.int4range"),
            ("SELECT public.fa(), public.fb()", "s.\"float\"|s.\"float\""),
        ],
    );
}

#[test]
fn a_writing_sql_body_reads_a_quoted_keyword_named_domain() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TABLE public.log (a int)", ""),
            ("CREATE DOMAIN public.\"float\" AS text", ""),
            (
                "CREATE FUNCTION public.w() RETURNS text LANGUAGE sql AS \
                 $$INSERT INTO public.log VALUES (1); SELECT pg_typeof('1'::\"float\")::text$$",
                "",
            ),
            ("SELECT public.w()", "\"float\""),
            (
                "CREATE FUNCTION public.ws() RETURNS SETOF text LANGUAGE sql AS \
                 $$INSERT INTO public.log VALUES (2); SELECT pg_typeof('1'::\"float\")::text$$",
                "",
            ),
            ("SELECT * FROM public.ws()", "\"float\""),
            (
                "CREATE FUNCTION public.r() RETURNS text LANGUAGE sql AS \
                 $$SELECT pg_typeof('1'::\"float\")::text$$",
                "",
            ),
            ("SELECT public.r()", "\"float\""),
            ("SELECT count(*) FROM public.log", "2"),
        ],
    );
}
