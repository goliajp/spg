//! 9.2.0 — a row trigger's body reads a built-in type name under the
//! session's search path, where a table `s.int4range` comes before
//! `pg_catalog`: `'(1)'::int4range` is then a row of that table, whether the
//! body reads tables, writes them, or does neither. Expected values are
//! PostgreSQL 18.6's.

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
            ("CREATE TABLE public.t (x text)", ""),
            ("CREATE TABLE public.u (x text, y text)", ""),
            ("CREATE TABLE public.l (x text)", ""),
        ],
    );
    e
}

#[test]
fn a_before_trigger_that_reads_no_table_reads_a_shadowed_type() {
    let mut e = shadowing_schema();
    all(
        &mut e,
        &[
            (
                "CREATE FUNCTION public.tf() RETURNS trigger LANGUAGE plpgsql AS \
                 $$BEGIN NEW.x := pg_typeof('(1)'::int4range)::text; RETURN NEW; END$$",
                "",
            ),
            (
                "CREATE TRIGGER b BEFORE INSERT OR UPDATE ON public.t \
                 FOR EACH ROW EXECUTE FUNCTION public.tf()",
                "",
            ),
            ("SET search_path = s, pg_catalog", ""),
            ("INSERT INTO public.t VALUES (NULL)", ""),
            ("SELECT x FROM public.t", "int4range"),
            ("INSERT INTO public.t VALUES (NULL), (NULL)", ""),
            ("UPDATE public.t SET x = NULL", ""),
            (
                "SELECT count(*), min(x), max(x) FROM public.t",
                "3|int4range|int4range",
            ),
        ],
    );
}

#[test]
fn a_trigger_that_reads_or_writes_a_table_reads_a_shadowed_type() {
    let mut e = shadowing_schema();
    all(
        &mut e,
        &[
            (
                "CREATE FUNCTION public.tg() RETURNS trigger LANGUAGE plpgsql AS \
                 $$BEGIN NEW.y := (SELECT count(*) FROM public.u)::text; \
                 NEW.x := pg_typeof('(1)'::int4range)::text; RETURN NEW; END$$",
                "",
            ),
            (
                "CREATE TRIGGER b BEFORE INSERT ON public.u \
                 FOR EACH ROW EXECUTE FUNCTION public.tg()",
                "",
            ),
            (
                "CREATE FUNCTION public.ta() RETURNS trigger LANGUAGE plpgsql AS \
                 $$BEGIN INSERT INTO public.l VALUES (pg_typeof('(1)'::int4range)::text); \
                 RETURN NULL; END$$",
                "",
            ),
            (
                "CREATE TRIGGER a AFTER INSERT OR DELETE ON public.u \
                 FOR EACH ROW EXECUTE FUNCTION public.ta()",
                "",
            ),
            ("SET search_path = s, pg_catalog", ""),
            ("INSERT INTO public.u VALUES (NULL)", ""),
            ("SELECT x, y FROM public.u", "int4range|0"),
            ("DELETE FROM public.u", ""),
            ("SELECT count(*), min(x) FROM public.l", "2|int4range"),
        ],
    );
}

#[test]
fn a_trigger_on_the_default_path_reads_the_built_in() {
    let mut e = shadowing_schema();
    all(
        &mut e,
        &[
            (
                "CREATE FUNCTION public.tf() RETURNS trigger LANGUAGE plpgsql AS \
                 $$BEGIN NEW.x := pg_typeof('[1,2)'::int4range)::text; RETURN NEW; END$$",
                "",
            ),
            (
                "CREATE TRIGGER b BEFORE INSERT ON public.t \
                 FOR EACH ROW EXECUTE FUNCTION public.tf()",
                "",
            ),
            ("INSERT INTO public.t VALUES (NULL)", ""),
            ("SELECT x FROM public.t", "int4range"),
        ],
    );
}
