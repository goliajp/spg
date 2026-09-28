//! 9.2.0 — a type knows where it is used.
//!
//! `ALTER TYPE e RENAME TO e2` left every column of type `e` naming a type
//! that no longer existed, and `DROP TYPE` / `DROP DOMAIN` dropped a type
//! columns still used, ignoring RESTRICT and CASCADE. Answers measured on
//! PostgreSQL 18.6.

use spg_engine::{Engine, QueryResult};

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}"));
}

fn err(e: &mut Engine, sql: &str) -> String {
    let err = e.execute(sql).expect_err(sql);
    let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
    let msg = msg.strip_prefix("unsupported: ").unwrap_or(&msg);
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

#[test]
fn a_renamed_type_keeps_its_columns() {
    let mut e = Engine::new();
    ok(&mut e, "CREATE TYPE ce AS ENUM ('a', 'b')");
    ok(&mut e, "CREATE TABLE ct (id int, e ce)");
    ok(&mut e, "INSERT INTO ct VALUES (1, 'a')");
    ok(&mut e, "ALTER TYPE ce RENAME TO ce2");
    assert_eq!(
        col(
            &mut e,
            "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
             WHERE attrelid = 'ct'::regclass AND attname = 'e'"
        ),
        "ce2"
    );
    assert_eq!(col(&mut e, "SELECT e, pg_typeof(e) FROM ct"), "a|ce2");
    ok(&mut e, "INSERT INTO ct VALUES (2, 'b')");
    assert!(err(&mut e, "INSERT INTO ct VALUES (3, 'z')").starts_with("22P02"));
}

#[test]
fn a_used_type_is_dropped_only_with_cascade() {
    let mut e = Engine::new();
    ok(&mut e, "CREATE TYPE ce3 AS ENUM ('a')");
    ok(&mut e, "CREATE TABLE ct3 (id int, e ce3)");
    ok(&mut e, "CREATE TYPE cc3 AS (x ce3, y int)");
    assert_eq!(
        err(&mut e, "DROP TYPE ce3"),
        "2BP01 cannot drop type ce3 because other objects depend on it\n\
         DETAIL:  column e of table ct3 depends on type ce3\n\
         column x of composite type cc3 depends on type ce3\n\
         HINT:  Use DROP ... CASCADE to drop the dependent objects too."
    );
    assert!(err(&mut e, "DROP TYPE ce3 RESTRICT").starts_with("2BP01"));
    ok(&mut e, "DROP TYPE ce3 CASCADE");
    assert_eq!(
        col(
            &mut e,
            "SELECT string_agg(column_name, ',') FROM information_schema.columns \
             WHERE table_name = 'ct3'"
        ),
        "id"
    );
    assert_eq!(col(&mut e, "SELECT (ROW(5)::cc3).y"), "5");
}

#[test]
fn a_used_domain_is_dropped_only_with_cascade() {
    let mut e = Engine::new();
    ok(&mut e, "CREATE DOMAIN cdom AS int CHECK (VALUE > 0)");
    ok(&mut e, "CREATE DOMAIN cdom2 AS cdom");
    ok(&mut e, "CREATE TABLE ct2 (id int, d cdom2)");
    assert_eq!(
        err(&mut e, "DROP DOMAIN cdom"),
        "2BP01 cannot drop type cdom because other objects depend on it\n\
         DETAIL:  type cdom2 depends on type cdom\n\
         column d of table ct2 depends on type cdom2\n\
         HINT:  Use DROP ... CASCADE to drop the dependent objects too."
    );
    ok(&mut e, "DROP DOMAIN cdom CASCADE");
    assert_eq!(
        col(
            &mut e,
            "SELECT count(*) FROM pg_type WHERE typname IN ('cdom', 'cdom2')"
        ),
        "0"
    );
    ok(&mut e, "INSERT INTO ct2 VALUES (1)");
}

/// A composite field of an enum or a domain holds what that type may, and
/// follows the type through a rename.
#[test]
fn a_composite_field_holds_its_types_values() {
    let mut e = Engine::new();
    ok(&mut e, "CREATE TYPE fe AS ENUM ('a')");
    ok(&mut e, "CREATE TYPE fc AS (x fe, y int)");
    assert_eq!(
        err(&mut e, "SELECT ROW('z', 1)::fc"),
        "22P02 invalid input value for enum fe: \"z\""
    );
    assert_eq!(col(&mut e, "SELECT (ROW('a', 1)::fc).x"), "a");
    // and keeps it through a table
    ok(&mut e, "CREATE TABLE ft (c fc)");
    ok(&mut e, "INSERT INTO ft VALUES (ROW('a', 1))");
    assert_eq!(col(&mut e, "SELECT c, (c).x FROM ft"), "(a,1)|a");
    ok(&mut e, "CREATE DOMAIN fd AS int CHECK (VALUE > 0)");
    ok(&mut e, "CREATE TYPE fc2 AS (d fd)");
    assert_eq!(
        err(&mut e, "SELECT ROW(-1)::fc2"),
        "23514 value for domain fd violates check constraint \"fd_check\""
    );
    ok(&mut e, "ALTER TYPE fe RENAME TO fe2");
    assert_eq!(
        err(&mut e, "SELECT ROW('z', 1)::fc"),
        "22P02 invalid input value for enum fe2: \"z\""
    );
    ok(&mut e, "CREATE DOMAIN fd2 AS fd");
    ok(&mut e, "ALTER DOMAIN fd RENAME TO fd3");
    assert_eq!(
        err(&mut e, "SELECT (-1)::fd2"),
        "23514 value for domain fd2 violates check constraint \"fd_check\""
    );
}
