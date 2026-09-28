//! 9.2.0 — an enum, a composite type or a domain belongs to a schema, as on
//! PostgreSQL 18.6.
//!
//! A type name carried no schema: `CREATE TYPE ts.e` landed in `public`, a
//! second `e` there was "already exists", `'a'::ts.e` parsed as a field
//! `e` of a cast to a type called `ts`, pg_type said every type was in
//! `public`, and `DROP SCHEMA ts` left its types behind. Values measured
//! against PostgreSQL 18.6.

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
    ok(&mut e, "CREATE SCHEMA ts");
    ok(&mut e, "CREATE TYPE ts.e AS ENUM ('a')");
    ok(&mut e, "CREATE TYPE e AS ENUM ('b')");
    e
}

const TYPES: &str = "SELECT typname, typnamespace::regnamespace::text FROM pg_type \
                     WHERE typname IN ('e', 'e2', 'd', 'c') ORDER BY 2, 1";

#[test]
fn the_same_name_lives_in_two_schemas() {
    let mut e = seeded();
    assert_eq!(col(&mut e, TYPES), "e|public,e|ts");
    ok(&mut e, "CREATE TABLE te (c ts.e DEFAULT 'a'::ts.e, d e)");
    ok(&mut e, "INSERT INTO te (d) VALUES ('b')");
    assert_eq!(
        err(&mut e, "INSERT INTO te VALUES ('b', 'b')"),
        "22P02 invalid input value for enum ts.e: \"b\""
    );
    assert_eq!(
        col(
            &mut e,
            "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
             WHERE attrelid = 'te'::regclass AND attnum > 0 ORDER BY attnum"
        ),
        "ts.e,e"
    );
}

#[test]
fn a_cast_names_the_type_its_schema_says() {
    let mut e = seeded();
    assert_eq!(col(&mut e, "SELECT 'a'::ts.e"), "a");
    assert_eq!(
        err(&mut e, "SELECT 'a'::e"),
        "22P02 invalid input value for enum e: \"a\""
    );
    ok(&mut e, "SET search_path = ts, public");
    assert_eq!(col(&mut e, "SELECT 'a'::e"), "a");
    // Every reader of the cast sees the same type, not public's `e`.
    assert_eq!(col(&mut e, "SELECT enum_range(NULL::e)::text"), "{a}");
    ok(&mut e, "RESET search_path");
    ok(&mut e, "CREATE DOMAIN ts.d AS int CHECK (VALUE > 0)");
    assert_eq!(
        err(&mut e, "SELECT (-1)::ts.d"),
        "23514 value for domain ts.d violates check constraint \"d_check\""
    );
}

#[test]
fn ddl_reaches_the_type_it_names() {
    let mut e = seeded();
    ok(&mut e, "ALTER TYPE ts.e ADD VALUE 'z'");
    assert_eq!(col(&mut e, "SELECT enum_range(NULL::ts.e)::text"), "{a,z}");
    assert_eq!(col(&mut e, "SELECT enum_range(NULL::e)::text"), "{b}");
    ok(&mut e, "ALTER TYPE ts.e RENAME TO e2");
    ok(&mut e, "CREATE DOMAIN ts.d AS int");
    assert_eq!(col(&mut e, TYPES), "e|public,d|ts,e2|ts");
    assert_eq!(
        err(&mut e, "CREATE TYPE nosuch.x AS ENUM ('a')"),
        "3F000 schema \"nosuch\" does not exist"
    );
    ok(&mut e, "DROP TYPE ts.e2");
    assert_eq!(col(&mut e, TYPES), "e|public,d|ts");
}

#[test]
fn a_schema_takes_its_types_with_it() {
    let mut e = seeded();
    ok(&mut e, "CREATE DOMAIN ts.d AS int");
    ok(&mut e, "CREATE TYPE ts.c AS (x int)");
    assert!(err(&mut e, "DROP SCHEMA ts").starts_with("2BP01 cannot drop schema ts"));
    ok(&mut e, "DROP SCHEMA ts CASCADE");
    assert_eq!(col(&mut e, TYPES), "e|public");
    assert_eq!(col(&mut e, "SELECT 'b'::e"), "b");
}
