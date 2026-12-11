//! 9.2.0 — a body that moves its search path reads a bound cursor's query
//! on the new path when it opens it, wherever the OPEN or FOR is: the
//! cursor is declared by the blocks around the statement, which the body
//! read again whole keeps; a WHILE condition is read again each time
//! round. Expected values are PostgreSQL 18.6's.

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

const PROBE: &str = "pg_typeof(NULL::int4range)::oid = 3904";

#[test]
fn a_bound_cursor_is_opened_on_the_path_taken_before_it() {
    let mut e = shadowing_schema();
    let cur = format!(
        "CREATE FUNCTION public.cur() RETURNS text LANGUAGE plpgsql AS $$\
         DECLARE c CURSOR FOR SELECT {PROBE} AS b; r record; o text := ''; BEGIN \
         OPEN c; FETCH c INTO r; CLOSE c; o := o || r.b; \
         SET search_path = s, pg_catalog; \
         OPEN c; FETCH c INTO r; CLOSE c; o := o || r.b; \
         FOR r IN c LOOP o := o || r.b; END LOOP; \
         RESET search_path; \
         FOR r IN c LOOP o := o || r.b; END LOOP; RETURN o; END$$"
    );
    let args = format!(
        "CREATE FUNCTION public.args() RETURNS text LANGUAGE plpgsql AS $$\
         DECLARE c CURSOR (p int) FOR SELECT {PROBE} AS b WHERE p > 0; r record; \
         o text := ''; BEGIN SET search_path = s, pg_catalog; \
         OPEN c(2); FETCH c INTO r; CLOSE c; o := o || r.b; \
         OPEN c(p := 3); FETCH c INTO r; CLOSE c; o := o || r.b; \
         FOR r IN c(4) LOOP o := o || r.b; END LOOP; RESET search_path; RETURN o; END$$"
    );
    // a body with no type name in it at all
    let notype = "CREATE FUNCTION public.notype() RETURNS int LANGUAGE plpgsql AS $$\
         DECLARE c CURSOR FOR SELECT 1 AS b; r record; n int := 0; BEGIN \
         SET search_path = s, pg_catalog; OPEN c; MOVE c; CLOSE c; \
         FOR r IN c LOOP n := n + r.b; END LOOP; RESET search_path; RETURN n; END$$";
    let pr = format!(
        "CREATE PROCEDURE public.pr(INOUT o text) LANGUAGE plpgsql AS $$\
         DECLARE c CURSOR FOR SELECT {PROBE} AS b; r record; BEGIN \
         SET search_path = s, pg_catalog; OPEN c; FETCH c INTO r; CLOSE c; o := r.b; \
         RESET search_path; END$$"
    );
    let r#do = format!(
        "DO $$DECLARE c CURSOR FOR SELECT {PROBE} AS b; r record; BEGIN \
         SET search_path = s, pg_catalog; OPEN c; FETCH c INTO r; CLOSE c; \
         RESET search_path; RAISE EXCEPTION 'do=%', r.b; END$$"
    );
    all(
        &mut e,
        &[
            (&cur, ""),
            ("SELECT public.cur()", "truefalsefalsetrue"),
            (&args, ""),
            ("SELECT public.args()", "falsefalsefalse"),
            (notype, ""),
            ("SELECT public.notype()", "1"),
            (&pr, ""),
            ("CALL public.pr(NULL)", "false"),
            (&r#do, "ERROR:  P0001: do=f"),
            ("RESET search_path", ""),
            ("SELECT pg_typeof(NULL::int4range)::oid = 3904", "t"),
        ],
    );
}

#[test]
fn a_cursor_a_nested_block_declares_is_opened_on_the_path_in_every_holder() {
    let mut e = shadowing_schema();
    let holders = format!(
        "CREATE FUNCTION public.holders() RETURNS text LANGUAGE plpgsql AS $$\
         DECLARE r record; o text := ''; i int := 0; BEGIN \
         DECLARE c CURSOR FOR SELECT {PROBE} AS b; BEGIN \
           SET search_path = s, pg_catalog; \
           OPEN c; FETCH c INTO r; CLOSE c; o := o || 'nested=' || r.b; \
           CASE WHEN true THEN OPEN c; FETCH c INTO r; CLOSE c; o := o || ' case=' || r.b; END CASE; \
           WHILE i < 1 LOOP i := i + 1; OPEN c; FETCH c INTO r; CLOSE c; \
             o := o || ' while=' || r.b; END LOOP; \
           BEGIN PERFORM 1/0; EXCEPTION WHEN division_by_zero THEN \
             OPEN c; FETCH c INTO r; CLOSE c; o := o || ' handler=' || r.b; END; \
           IF true THEN FOR r IN c LOOP o := o || ' if-for=' || r.b; END LOOP; END IF; \
         END; RESET search_path; RETURN o; END$$"
    );
    all(
        &mut e,
        &[
            (&holders, ""),
            (
                "SELECT public.holders()",
                "nested=false case=false while=false handler=false if-for=false",
            ),
            ("SELECT pg_typeof(NULL::int4range)::oid = 3904", "t"),
        ],
    );
}

#[test]
fn a_trigger_body_opens_its_bound_cursor_on_the_path_it_took() {
    let mut e = shadowing_schema();
    let tf = format!(
        "CREATE FUNCTION public.tf() RETURNS trigger LANGUAGE plpgsql AS $$\
         DECLARE c CURSOR (k int) FOR SELECT {PROBE} AS x WHERE k > 0; r record; BEGIN \
         PERFORM set_config('search_path', 's, pg_catalog', true); \
         OPEN c(1); FETCH c INTO r; CLOSE c; NEW.b := 'open=' || r.x::text; \
         FOR r IN c(2) LOOP NEW.b := NEW.b || ' for=' || r.x::text; END LOOP; \
         IF true THEN OPEN c(3); FETCH c INTO r; CLOSE c; \
           NEW.b := NEW.b || ' in-if=' || r.x::text; END IF; \
         RETURN NEW; END$$"
    );
    all(
        &mut e,
        &[
            ("CREATE TABLE public.t (a int, b text)", ""),
            (&tf, ""),
            (
                "CREATE TRIGGER tr BEFORE INSERT ON public.t \
                 FOR EACH ROW EXECUTE FUNCTION public.tf()",
                "",
            ),
            ("BEGIN", ""),
            ("INSERT INTO public.t VALUES (1)", ""),
            ("COMMIT", ""),
            (
                "SELECT a, b FROM public.t",
                "1|open=false for=false in-if=false",
            ),
        ],
    );
}

#[test]
fn a_while_condition_is_read_again_each_time_round_once_the_path_moved() {
    let mut e = shadowing_schema();
    let wh = format!(
        "CREATE FUNCTION public.wh() RETURNS int LANGUAGE plpgsql AS $$\
         DECLARE i int := 0; BEGIN WHILE {PROBE} LOOP i := i + 1; EXIT WHEN i > 3; \
         SET search_path = s, pg_catalog; END LOOP; RESET search_path; RETURN i; END$$"
    );
    all(
        &mut e,
        &[
            (&wh, ""),
            ("SELECT public.wh()", "1"),
            ("SELECT public.wh()", "1"),
        ],
    );
}
