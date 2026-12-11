//! 9.2.0 — the text an EXECUTE in a body runs is read on the search path
//! of the moment it runs: the one the body moved to in a body run live,
//! the session's in a body that cannot move it. Expected values are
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
        ],
    );
    e
}

const PROBE: &str = "SELECT pg_typeof(NULL::int4range)::oid = 3904";

#[test]
fn dynamic_sql_in_a_body_reads_the_path_of_the_moment() {
    let mut e = shadowing_schema();
    let dyn_fn = format!(
        "CREATE FUNCTION public.dyn() RETURNS text LANGUAGE plpgsql AS $$\
         DECLARE b boolean; o text := ''; r record; c refcursor; BEGIN \
         EXECUTE '{PROBE}' INTO b; o := o || 'before=' || b; \
         SET search_path = s, pg_catalog; \
         EXECUTE '{PROBE}' INTO b; o := o || ' execute=' || b; \
         FOR r IN EXECUTE '{PROBE} AS x' LOOP o := o || ' for=' || r.x; END LOOP; \
         OPEN c FOR EXECUTE '{PROBE} AS x'; FETCH c INTO r; CLOSE c; o := o || ' open=' || r.x; \
         RESET search_path; RETURN o; END$$"
    );
    let rq = format!(
        "CREATE FUNCTION public.rq() RETURNS SETOF boolean LANGUAGE plpgsql AS $$BEGIN \
         SET search_path = s, pg_catalog; RETURN QUERY EXECUTE '{PROBE}'; \
         RESET search_path; END$$"
    );
    let r#do = format!(
        "DO $$DECLARE b boolean; BEGIN SET search_path = s, pg_catalog; \
         EXECUTE '{PROBE}' INTO b; RESET search_path; RAISE EXCEPTION 'do=%', b; END$$"
    );
    all(
        &mut e,
        &[
            (&dyn_fn, ""),
            (
                "SELECT public.dyn()",
                "before=true execute=false for=false open=false",
            ),
            (&rq, ""),
            ("SELECT * FROM public.rq()", "f"),
            (&r#do, "ERROR:  P0001: do=f"),
            ("RESET search_path", ""),
        ],
    );
}

#[test]
fn dynamic_sql_in_a_body_that_cannot_move_the_path_reads_the_sessions() {
    let mut e = shadowing_schema();
    let ro = format!(
        "CREATE FUNCTION public.ro() RETURNS boolean LANGUAGE plpgsql STABLE AS $$\
         DECLARE b boolean; BEGIN EXECUTE '{PROBE}' INTO b; RETURN b; END$$"
    );
    let tf = format!(
        "CREATE FUNCTION public.tf() RETURNS trigger LANGUAGE plpgsql AS $$\
         DECLARE b boolean; BEGIN EXECUTE '{PROBE}' INTO b; \
         NEW.b := 'builtin=' || b; RETURN NEW; END$$"
    );
    all(
        &mut e,
        &[
            (&ro, ""),
            ("SELECT public.ro()", "t"),
            ("CREATE TABLE public.t (a int, b text)", ""),
            ("INSERT INTO public.t VALUES (1, '')", ""),
            (&tf, ""),
            (
                "CREATE TRIGGER tr BEFORE UPDATE ON public.t \
                 FOR EACH ROW EXECUTE FUNCTION public.tf()",
                "",
            ),
            ("UPDATE public.t SET a = 2", ""),
            ("SELECT b FROM public.t", "builtin=true"),
            ("SET search_path = s, pg_catalog", ""),
            ("SELECT public.ro()", "f"),
            ("UPDATE public.t SET a = 3", ""),
            ("SELECT b FROM public.t", "builtin=false"),
            ("RESET search_path", ""),
        ],
    );
}
