//! 9.2.0 — a setting a routine or its SET LOCAL changed is put back at the
//! end of the routine or the statement as a SET puts it: the type names
//! and relations the path reaches, and a string's escapes, follow it.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn all(e: &mut Engine, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(run(e, sql), *want, "{sql}");
    }
}

const PROBE: &str = "SELECT pg_typeof(NULL::int4range)::oid = 3904";

#[test]
fn a_local_path_a_routine_took_ends_with_its_statement() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s", ""),
            ("CREATE TABLE s.int4range (a int)", ""),
            ("CREATE TABLE s.only_s (a int)", ""),
            (
                "CREATE FUNCTION public.fm() RETURNS text LANGUAGE plpgsql AS $$BEGIN \
                 PERFORM set_config('search_path', 's, pg_catalog', true); \
                 RETURN current_setting('search_path'); END$$",
                "",
            ),
            (
                "CREATE FUNCTION public.fc() RETURNS text LANGUAGE plpgsql \
                 SET work_mem = '1MB' AS $$BEGIN \
                 PERFORM set_config('search_path', 's, pg_catalog', true); \
                 RETURN current_setting('search_path'); END$$",
                "",
            ),
            ("SELECT public.fm()", "s, pg_catalog"),
            ("SHOW search_path", "\"$user\", public"),
            (PROBE, "t"),
            (
                "SELECT count(*) FROM only_s",
                "ERROR:  42P01: relation \"only_s\" does not exist",
            ),
            ("SELECT public.fc()", "s, pg_catalog"),
            ("SHOW work_mem", "4MB"),
            (PROBE, "t"),
            (
                "SELECT count(*) FROM only_s",
                "ERROR:  42P01: relation \"only_s\" does not exist",
            ),
            ("BEGIN", ""),
            ("SELECT public.fm()", "s, pg_catalog"),
            (PROBE, "f"),
            ("COMMIT", ""),
            (PROBE, "t"),
        ],
    );
}

#[test]
fn escapes_a_routine_turned_on_end_with_it() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            (
                "CREATE FUNCTION public.sc() RETURNS text LANGUAGE plpgsql AS $$BEGIN \
                 PERFORM set_config('standard_conforming_strings', 'off', true); \
                 RETURN current_setting('standard_conforming_strings'); END$$",
                "",
            ),
            (
                "CREATE FUNCTION public.sc2() RETURNS text LANGUAGE plpgsql \
                 SET standard_conforming_strings = off AS $$BEGIN \
                 RETURN current_setting('standard_conforming_strings'); END$$",
                "",
            ),
            ("SELECT public.sc()", "off"),
            ("SHOW standard_conforming_strings", "on"),
            ("SELECT length('a\\b')", "3"),
            ("SELECT public.sc2()", "off"),
            ("SELECT length('a\\b')", "3"),
            ("SET standard_conforming_strings = off", ""),
            ("RESET standard_conforming_strings", ""),
            ("SELECT length('a\\b')", "3"),
        ],
    );
}
