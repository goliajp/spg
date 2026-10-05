//! 9.2.0 — a function belongs to a schema, as on PostgreSQL 18.6.
//!
//! A function name carried no schema: `CREATE FUNCTION fs.f()` landed in
//! `public`, a second `f()` there was "already exists", `f()` and
//! `public.f()` both ran fs's function, `CREATE OR REPLACE FUNCTION fs.f()`
//! replaced public's without a word, and `DROP FUNCTION fs.f()` dropped the
//! only one there was. `DROP SCHEMA fs` left its functions behind in
//! `public`. Values measured against PostgreSQL 18.6.

use spg_engine::{Engine, QueryResult};

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}"));
}

fn err(e: &mut Engine, sql: &str) -> String {
    let err = e.execute(sql).expect_err(sql);
    let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
    let msg = msg
        .strip_prefix("eval: type mismatch: ")
        .or_else(|| msg.strip_prefix("unsupported: "))
        .unwrap_or(&msg);
    format!("{code} {msg}")
}

fn col(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}")) {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join(","),
        other => panic!("{sql}: {other:?}"),
    }
}

fn seeded() -> Engine {
    let mut e = Engine::new();
    ok(&mut e, "CREATE SCHEMA fs");
    ok(
        &mut e,
        "CREATE FUNCTION fs.f() RETURNS int LANGUAGE sql AS 'SELECT 2'",
    );
    ok(
        &mut e,
        "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
    );
    e
}

const PROCS: &str = "SELECT proname, pronamespace::regnamespace::text FROM pg_proc \
                     WHERE proname IN ('f', 'g') ORDER BY 2, 1";

#[test]
fn the_same_name_lives_in_two_schemas() {
    let mut e = seeded();
    assert_eq!(col(&mut e, "SELECT fs.f(), f(), public.f()"), "2|1|1");
    assert_eq!(col(&mut e, PROCS), "f|fs,f|public");
    ok(
        &mut e,
        "CREATE OR REPLACE FUNCTION fs.f() RETURNS int LANGUAGE sql AS 'SELECT 3'",
    );
    assert_eq!(col(&mut e, "SELECT fs.f(), f()"), "3|1");
    ok(&mut e, "SET search_path = fs, public");
    assert_eq!(col(&mut e, "SELECT f()"), "3");
    ok(&mut e, "RESET search_path");
    ok(&mut e, "DROP FUNCTION fs.f()");
    assert_eq!(col(&mut e, "SELECT f()"), "1");
    assert_eq!(col(&mut e, PROCS), "f|public");
}

#[test]
fn a_name_is_looked_up_where_it_says() {
    let mut e = seeded();
    assert_eq!(
        err(&mut e, "SELECT fs.nosuch()"),
        "42883 function fs.nosuch() does not exist\nHINT:  No function matches the given name and argument types. You might need to add explicit type casts."
    );
    assert_eq!(
        err(
            &mut e,
            "CREATE FUNCTION nosuch.g() RETURNS int LANGUAGE sql AS 'SELECT 1'"
        ),
        "3F000 schema \"nosuch\" does not exist"
    );
    // An unqualified CREATE goes to the first schema on the path.
    ok(&mut e, "SET search_path = fs, public");
    ok(
        &mut e,
        "CREATE FUNCTION g() RETURNS int LANGUAGE sql AS 'SELECT 7'",
    );
    ok(&mut e, "RESET search_path");
    assert_eq!(col(&mut e, PROCS), "f|fs,g|fs,f|public");
    assert_eq!(
        err(&mut e, "SELECT g()"),
        "42883 function g() does not exist\nHINT:  No function matches the given name and argument types. You might need to add explicit type casts."
    );
    assert_eq!(col(&mut e, "SELECT fs.g()"), "7");
    assert_eq!(col(&mut e, "SELECT 'fs.f'::regproc::text"), "fs.f");
    // A built-in lives in pg_catalog, not in public.
    assert_eq!(
        err(&mut e, "SELECT public.lower('X')"),
        "42883 function public.lower(unknown) does not exist\nHINT:  No function matches the given name and argument types. You might need to add explicit type casts."
    );
}

/// The first schema on the path hides a later one's function of the same
/// signature, so the name is not ambiguous.
#[test]
fn an_earlier_schema_hides_a_later_ones_twin() {
    let mut e = seeded();
    ok(&mut e, "SET search_path = fs, public");
    ok(&mut e, "DROP FUNCTION f()");
    ok(&mut e, "RESET search_path");
    assert_eq!(col(&mut e, PROCS), "f|public");
}

#[test]
fn grants_owners_and_definitions_reach_the_one_named() {
    let mut e = seeded();
    ok(&mut e, "CREATE ROLE fr");
    ok(&mut e, "GRANT EXECUTE ON FUNCTION fs.f() TO fr");
    ok(&mut e, "ALTER FUNCTION fs.f() OWNER TO fr");
    assert_eq!(
        col(
            &mut e,
            "SELECT pronamespace::regnamespace::text, pg_get_userbyid(proowner), proacl IS NULL \
             FROM pg_proc WHERE proname = 'f' ORDER BY 1"
        ),
        "fs|fr|false,public|admin|true"
    );
    let def = col(
        &mut e,
        "SELECT pg_get_functiondef(p.oid) FROM pg_proc p \
         JOIN pg_namespace n ON n.oid = p.pronamespace WHERE proname = 'f' AND nspname = 'fs'",
    );
    assert!(
        def.starts_with("CREATE OR REPLACE FUNCTION fs.f()"),
        "{def}"
    );
    assert!(def.contains("SELECT 2"), "{def}");
    assert_eq!(
        col(
            &mut e,
            "SELECT has_function_privilege('fr', 'fs.f()', 'EXECUTE')"
        ),
        "true"
    );
}

#[test]
fn a_schema_takes_its_functions_with_it() {
    let mut e = seeded();
    ok(
        &mut e,
        "CREATE FUNCTION fs.g(int) RETURNS int LANGUAGE sql AS 'SELECT 1'",
    );
    assert_eq!(
        err(&mut e, "DROP SCHEMA fs"),
        "2BP01 cannot drop schema fs because other objects depend on it\n\
         DETAIL:  function fs.f() depends on schema fs\n\
         function fs.g(integer) depends on schema fs\n\
         HINT:  Use DROP ... CASCADE to drop the dependent objects too."
    );
    ok(&mut e, "DROP SCHEMA fs CASCADE");
    assert_eq!(col(&mut e, PROCS), "f|public");
    assert_eq!(col(&mut e, "SELECT f()"), "1");
}

#[test]
fn a_trigger_runs_the_function_it_names() {
    let mut e = seeded();
    ok(&mut e, "CREATE TABLE tt (a int)");
    ok(
        &mut e,
        "CREATE FUNCTION fs.trg() RETURNS trigger LANGUAGE plpgsql AS \
         $$BEGIN NEW.a := NEW.a * 10; RETURN NEW; END$$",
    );
    ok(
        &mut e,
        "CREATE TRIGGER t1 BEFORE INSERT ON tt FOR EACH ROW EXECUTE FUNCTION fs.trg()",
    );
    ok(&mut e, "INSERT INTO tt VALUES (4)");
    assert_eq!(col(&mut e, "SELECT a FROM tt"), "40");
}

/// pg_dump writes an extension's function with the schema it lives in.
#[test]
fn a_qualified_call_still_reaches_an_extensions_function() {
    let mut e = Engine::new();
    ok(&mut e, "CREATE EXTENSION \"uuid-ossp\"");
    assert_eq!(
        col(&mut e, "SELECT length(public.uuid_generate_v4()::text)"),
        "36"
    );
}

/// A trigger keeps the function its name reached when it was made, not
/// whatever the name reaches later.
#[test]
fn a_trigger_keeps_the_function_the_path_gave_it() {
    let mut e = seeded();
    ok(&mut e, "CREATE TABLE tt (a int)");
    ok(
        &mut e,
        "CREATE FUNCTION fs.trg() RETURNS trigger LANGUAGE plpgsql AS \
         $$BEGIN NEW.a := NEW.a * 10; RETURN NEW; END$$",
    );
    ok(&mut e, "SET search_path = fs, public");
    ok(
        &mut e,
        "CREATE TRIGGER t1 BEFORE INSERT ON public.tt FOR EACH ROW EXECUTE FUNCTION trg()",
    );
    ok(&mut e, "RESET search_path");
    ok(&mut e, "INSERT INTO tt VALUES (5)");
    assert_eq!(col(&mut e, "SELECT a FROM tt"), "50");
}

#[test]
fn a_renamed_function_stays_in_its_schema() {
    let mut e = seeded();
    ok(&mut e, "ALTER FUNCTION fs.f() RENAME TO f2");
    assert_eq!(col(&mut e, "SELECT fs.f2(), f()"), "2|1");
    assert_eq!(
        col(
            &mut e,
            "SELECT proname, pronamespace::regnamespace::text FROM pg_proc \
             WHERE proname IN ('f', 'f2') ORDER BY 2, 1"
        ),
        "f2|fs,f|public"
    );
}
