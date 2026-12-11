//! 9.2.0 — a prepared statement is read again only when the search path
//! changed, and that reading binds its names as PREPARE bound them.
//! PostgreSQL 18.6 analyses a prepared statement again after a change of
//! `search_path`; a type created later that comes to shadow a built-in
//! under the same path leaves the statement as it was read. SPG read it
//! again whenever the shadowed type names changed and refused `EXECUTE p`
//! with 0A000. The new reading also resolved `FROM rvt, public.rvt` without
//! the qualified names PREPARE binds and refused it. The path compared is
//! the list of schemas in use, so a schema created after PREPARE changes
//! it and another spelling of the same list, or a role `$user` does not
//! name, does not. A PREPARE a DO block runs reports its own text, not
//! the message the DO came in. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

/// Each statement's answer; a `want` ending in `*` is the start of it.
fn all(e: &mut Engine, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        let got = run(e, sql);
        match want.strip_suffix('*') {
            Some(start) => assert!(got.starts_with(start), "{sql}: {got}"),
            None => assert_eq!(got, *want, "{sql}"),
        }
    }
}

#[test]
fn a_type_created_under_the_same_path_leaves_the_statement_as_read() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA rc", ""),
            ("SET search_path = rc, pg_catalog, public", ""),
            ("PREPARE p AS SELECT '1'::text AS v", ""),
            ("PREPARE p2 AS SELECT $1::text AS v", ""),
            ("CREATE TYPE rc.text AS ENUM ('a')", ""),
            ("EXECUTE p", "1"),
            ("EXECUTE p2('zz')", "zz"),
            ("DROP TYPE rc.text", ""),
            ("CREATE TABLE rc.text(x int)", ""),
            ("EXECUTE p", "1"),
            ("EXECUTE p2('zz')", "zz"),
        ],
    );
}

#[test]
fn a_path_change_that_shadows_nothing_new_moves_the_statement_to_it() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA re1", ""),
            ("CREATE SCHEMA re2", ""),
            ("SET search_path = re1, pg_catalog, public", ""),
            ("PREPARE q AS SELECT '1'::text AS v", ""),
            ("SET search_path = re2, pg_catalog, public", ""),
            ("EXECUTE q", "1"),
            ("CREATE TYPE re2.text AS ENUM ('a')", ""),
            ("EXECUTE q", "1"),
            ("SET search_path = re1, pg_catalog, public", ""),
            ("EXECUTE q", "1"),
        ],
    );
}

#[test]
fn a_reading_binds_qualified_names_as_prepare_binds_them() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA rv7", ""),
            ("CREATE TYPE rv7.text AS ENUM ('a')", ""),
            ("CREATE SCHEMA rv2", ""),
            ("CREATE TABLE public.rvt(v int)", ""),
            ("CREATE TABLE rv2.rvt(v int)", ""),
            ("INSERT INTO public.rvt VALUES (1)", ""),
            ("INSERT INTO rv2.rvt VALUES (2)", ""),
            ("SET search_path = rv7, rv2, pg_catalog, public", ""),
            (
                "PREPARE p2 AS SELECT * FROM rvt, public.rvt WHERE public.rvt.v = 1",
                "",
            ),
            ("EXECUTE p2", "2|1"),
            ("SET search_path = rv2, public", ""),
            ("EXECUTE p2", "2|1"),
        ],
    );
}

#[test]
fn a_schema_created_after_prepare_changes_the_path() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("SET search_path = later, pg_catalog, public", ""),
            ("PREPARE p AS SELECT '1'::text AS v", ""),
            ("PREPARE p2 AS SELECT $1::text AS v", ""),
            ("CREATE SCHEMA later", ""),
            ("CREATE TYPE later.text AS ENUM ('a')", ""),
            ("EXECUTE p", "ERROR:  22P02: invalid input value for enum *"),
            (
                "EXECUTE p2('zz')",
                "ERROR:  0A000: cached plan must not change result type",
            ),
        ],
    );
}

#[test]
fn another_spelling_of_the_same_schemas_is_the_same_path() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA rc", ""),
            ("SET search_path = rc, pg_catalog, public", ""),
            ("PREPARE p AS SELECT '1'::text AS v", ""),
            ("CREATE TYPE rc.text AS ENUM ('a')", ""),
            ("SET search_path = \"rc\",pg_catalog,  public", ""),
            ("EXECUTE p", "1"),
            ("SET search_path = nosuch, rc, pg_catalog, public", ""),
            ("EXECUTE p", "1"),
            ("SET search_path = rc, rc, pg_catalog, public", ""),
            ("EXECUTE p", "1"),
            ("SET search_path = public", ""),
            ("EXECUTE p", "1"),
        ],
    );
}

#[test]
fn a_role_counts_only_where_user_names_a_schema() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA rc", ""),
            ("CREATE ROLE rr1", ""),
            ("GRANT USAGE ON SCHEMA rc TO rr1", ""),
            ("SET search_path = rc, pg_catalog, public", ""),
            ("PREPARE p AS SELECT '1'::text AS v", ""),
            ("CREATE TYPE rc.text AS ENUM ('a')", ""),
            ("SET ROLE rr1", ""),
            ("EXECUTE p", "1"),
            ("RESET ROLE", ""),
            ("DEALLOCATE p", ""),
            ("CREATE ROLE rr2", ""),
            ("CREATE SCHEMA rr2 AUTHORIZATION rr2", ""),
            ("CREATE TYPE rr2.text AS ENUM ('a')", ""),
            ("SET search_path = \"$user\", pg_catalog, public", ""),
            ("PREPARE p AS SELECT $1::text AS v", ""),
            ("PREPARE q AS SELECT '1'::text AS v", ""),
            ("EXECUTE p('zz')", "zz"),
            ("SET ROLE rr2", ""),
            (
                "EXECUTE p('a')",
                "ERROR:  0A000: cached plan must not change result type",
            ),
            ("EXECUTE q", "ERROR:  22P02: invalid input value for enum *"),
            ("RESET ROLE", ""),
            ("EXECUTE p('zz')", "zz"),
        ],
    );
}

#[test]
fn user_and_the_role_spelled_out_are_the_same_path() {
    let mut e = Engine::new();
    let me = run(&mut e, "SELECT current_user");
    let (schema, ty) = (
        format!("CREATE SCHEMA \"{me}\""),
        format!("CREATE TYPE \"{me}\".text AS ENUM ('a')"),
    );
    let spelled = format!("SET search_path = \"{me}\",pg_catalog,  public");
    all(
        &mut e,
        &[
            (&schema, ""),
            ("SET search_path = \"$user\", pg_catalog, public", ""),
            ("PREPARE p AS SELECT '1'::text AS v", ""),
            (&ty, ""),
            (&spelled, ""),
            ("EXECUTE p", "1"),
            ("RESET search_path", ""),
            ("EXECUTE p", "1"),
            ("SET search_path = \"$user\", pg_catalog, public", ""),
            ("EXECUTE p", "ERROR:  22P02: invalid input value for enum *"),
        ],
    );
}

/// The host runs a multi-statement message one statement at a time and
/// names the message first, as the wire server does.
fn message(e: &mut Engine, text: &str, statements: &[&str]) {
    e.set_script_text(Some(text.into()));
    for sql in statements {
        assert!(!run(e, sql).starts_with("ERROR"), "{sql}");
    }
    e.set_script_text(None);
}

#[test]
fn a_prepare_a_do_block_runs_reports_its_own_text() {
    let mut e = Engine::new();
    let top = "SET search_path = public; PREPARE tp AS SELECT 2 AS v;";
    message(
        &mut e,
        top,
        &["SET search_path = public", "PREPARE tp AS SELECT 2 AS v"],
    );
    let do_block = "DO $$ BEGIN EXECUTE 'PREPARE dq AS SELECT 1'; END $$";
    message(
        &mut e,
        &format!("{do_block}; SELECT 1 AS x;"),
        &[do_block, "SELECT 1 AS x"],
    );
    let sql = "SELECT name, statement FROM pg_prepared_statements ORDER BY name";
    assert_eq!(
        run(&mut e, sql),
        format!("dq|PREPARE dq AS SELECT 1\ntp|{top}")
    );
}

// PostgreSQL 18.6 keeps the plan of a statement whose shadowing type was
// dropped and answers `cache lookup failed for type` (XX000) or reads the
// dropped type; SPG reads the statement again on the catalog it now has,
// an intentional difference, rather than fail on every EXECUTE after
#[test]
fn a_statement_whose_shadowing_type_was_dropped_is_read_again() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s2", ""),
            ("SET search_path = s2, pg_catalog", ""),
            ("CREATE TABLE s2.int4range (a int)", ""),
            (
                "PREPARE p AS SELECT pg_typeof(NULL::int4range)::oid = 3904",
                "",
            ),
            ("EXECUTE p", "f"),
            ("DROP TABLE s2.int4range", ""),
            ("EXECUTE p", "t"),
            ("EXECUTE p", "t"),
            ("RESET search_path", ""),
            ("PREPARE t1 AS SELECT pg_typeof(NULL::text)::oid = 25", ""),
            ("CREATE TEMP TABLE text (a int)", ""),
            ("EXECUTE t1", "f"),
            ("DROP TABLE pg_temp.text", ""),
            ("EXECUTE t1", "t"),
        ],
    );
}
