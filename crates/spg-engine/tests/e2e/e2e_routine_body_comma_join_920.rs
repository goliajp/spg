//! 9.2.0 — a SQL-standard routine body whose FROM lists schema-qualified
//! relations side by side, `FROM s2.u, public.t`, runs when called, with
//! or without aliases, through `s2.u.v` / `public.t.v`, in a JOIN, under
//! another path, and again after its printed definition is restored.
//! Expected values are PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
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
        Ok(_) => String::new(),
        Err(err) => format!("ERROR {err}"),
    }
}

const FUNCTIONS: [&str; 8] = [
    "CREATE FUNCTION f1() RETURNS bigint LANGUAGE sql \
     BEGIN ATOMIC SELECT count(*) FROM s2.u, public.t WHERE u.v = t.v; END",
    "CREATE FUNCTION f2() RETURNS bigint LANGUAGE sql \
     RETURN (SELECT count(*) FROM s2.u, public.t WHERE u.v = t.v)",
    "CREATE FUNCTION f3() RETURNS bigint LANGUAGE sql \
     BEGIN ATOMIC SELECT count(*) FROM s2.u x, public.t y WHERE x.v = y.v; END",
    "CREATE FUNCTION f4() RETURNS bigint LANGUAGE sql \
     BEGIN ATOMIC SELECT count(*) FROM s2.u, public.t WHERE s2.u.v = public.t.v; END",
    "CREATE FUNCTION f5() RETURNS bigint LANGUAGE sql \
     BEGIN ATOMIC SELECT count(*) FROM s2.u JOIN public.t ON u.v = t.v; END",
    // the same table name in both schemas, told apart by aliases
    "CREATE FUNCTION f7() RETURNS bigint LANGUAGE sql \
     BEGIN ATOMIC SELECT count(*) FROM s2.t a, public.t b WHERE a.v = b.v; END",
    "CREATE FUNCTION f10() RETURNS bigint LANGUAGE sql \
     BEGIN ATOMIC SELECT count(*) FROM s2.t a JOIN public.t ON a.v = t.v; END",
    "CREATE FUNCTION f11() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT count(*) \
     FROM s2.u, public.t, s2.t z WHERE u.v = t.v AND z.v = t.v; END",
];

const CALL: &str = "SELECT public.f1(), public.f2(), public.f3(), public.f4(), public.f5(), \
                    public.f7(), public.f9(), public.f10(), public.f11(), public.f13()";
const ALL: &str = "1|1|1|1|1|1|1|1|1|1";

fn setup() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE TABLE t(v int, w text)",
        "CREATE TABLE s2.t(v int)",
        "CREATE TABLE s2.u(v int)",
        "INSERT INTO t VALUES (1,'a'),(2,'b')",
        "INSERT INTO s2.t VALUES (2),(10)",
        "INSERT INTO s2.u VALUES (20),(2)",
    ] {
        assert!(!one(&mut e, sql).starts_with("ERROR"), "{sql}");
    }
    for sql in FUNCTIONS {
        assert!(!one(&mut e, sql).starts_with("ERROR"), "{sql}");
    }
    for sql in [
        "SET search_path = s2, public",
        "CREATE FUNCTION public.f9() RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM u, public.t WHERE u.v = t.v; END",
        "CREATE FUNCTION public.f13() RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM t x, public.t y WHERE x.v = y.v; END",
        "RESET search_path",
    ] {
        assert!(!one(&mut e, sql).starts_with("ERROR"), "{sql}");
    }
    e
}

#[test]
fn a_body_listing_schema_qualified_relations_runs_under_any_path() {
    let mut e = setup();
    assert_eq!(one(&mut e, CALL), ALL);
    for path in ["s2", "''", "s2, public"] {
        assert!(
            !one(&mut e, &format!("SET search_path = {path}")).starts_with("ERROR"),
            "{path}"
        );
        assert_eq!(one(&mut e, CALL), ALL, "search_path = {path}");
    }
}

/// Each definition pg_get_functiondef prints, under the default path and
/// under the empty one pg_dump sets, is restored and still answers.
#[test]
fn a_printed_body_listing_schema_qualified_relations_restores() {
    for path in ["public", "''"] {
        let mut e = setup();
        assert!(
            !one(&mut e, &format!("SET search_path = {path}")).starts_with("ERROR"),
            "{path}"
        );
        let names = one(
            &mut e,
            "SELECT p.proname FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n \
             ON n.oid = p.pronamespace WHERE n.nspname = 'public' ORDER BY 1",
        );
        assert_eq!(names, "f1,f10,f11,f13,f2,f3,f4,f5,f7,f9");
        for name in names.split(',') {
            let def = one(
                &mut e,
                &format!(
                    "SELECT pg_catalog.pg_get_functiondef('public.{name}'::pg_catalog.regproc)"
                ),
            );
            assert!(def.contains("public."), "{def}");
            let dropped = one(&mut e, &format!("DROP FUNCTION public.{name}()"));
            assert!(!dropped.starts_with("ERROR"), "{dropped}");
            let made = one(&mut e, &def);
            assert!(!made.starts_with("ERROR"), "{path}: {def}: {made}");
        }
        assert_eq!(one(&mut e, CALL), ALL, "restored under {path}");
    }
}
