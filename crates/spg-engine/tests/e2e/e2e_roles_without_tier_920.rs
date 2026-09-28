//! 9.2.0 — a role made with PostgreSQL's spelling acts on its grants alone.
//!
//! `CREATE ROLE r LOGIN` got SPG's `readonly` account tier, so r read every
//! table without a GRANT, while an INSERT it was granted was refused by the
//! tier. A schema's USAGE and CREATE were asked only of `public`, and
//! `CREATE SCHEMA` never asked for the database's CREATE. Answers measured
//! against PostgreSQL 18.6; the tiers written as `ROLE '…'` are SPG's own
//! and keep their meaning.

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

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}")) {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{sql}: {other:?}"),
    }
}

fn setup() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE cz (a int)",
        "INSERT INTO cz VALUES (1)",
        "CREATE TABLE cz2 (a int)",
        "CREATE ROLE czr LOGIN PASSWORD 'pw'",
        "CREATE USER tiered WITH PASSWORD 'pw' ROLE 'readonly'",
        "GRANT INSERT, SELECT ON cz2 TO czr",
        "CREATE SCHEMA qs",
        "CREATE TABLE qs.t (a int)",
        "GRANT SELECT ON qs.t TO czr",
    ] {
        ok(&mut e, sql);
    }
    e
}

fn as_user(mut e: Engine, user: &str) -> Engine {
    e.set_session_user(user);
    e.set_session_authenticated();
    e
}

#[test]
fn a_role_reads_and_writes_what_it_was_granted() {
    let mut e = as_user(setup(), "czr");
    assert_eq!(
        err(&mut e, "SELECT count(*) FROM cz"),
        "42501 permission denied for table cz"
    );
    ok(&mut e, "INSERT INTO cz2 VALUES (5)");
    assert_eq!(one(&mut e, "SELECT count(*) FROM cz2"), "1");
    assert_eq!(
        err(&mut e, "CREATE TABLE czown (a int)"),
        "42501 permission denied for schema public"
    );
    assert_eq!(
        one(&mut e, "SELECT has_table_privilege('cz', 'SELECT')"),
        "false"
    );
}

#[test]
fn a_schema_asks_for_usage_and_create() {
    let mut e = setup();
    ok(&mut e, "SET ROLE czr");
    assert_eq!(
        err(&mut e, "SELECT count(*) FROM qs.t"),
        "42501 permission denied for schema qs"
    );
    ok(&mut e, "RESET ROLE");
    ok(&mut e, "GRANT USAGE ON SCHEMA qs TO czr");
    ok(&mut e, "SET ROLE czr");
    assert_eq!(one(&mut e, "SELECT count(*) FROM qs.t"), "0");
    assert_eq!(
        err(&mut e, "CREATE TABLE qs.x (a int)"),
        "42501 permission denied for schema qs"
    );
    assert_eq!(
        err(&mut e, "CREATE SCHEMA mine"),
        "42501 permission denied for database spg"
    );
    ok(&mut e, "RESET ROLE");
    ok(&mut e, "GRANT CREATE ON SCHEMA qs TO czr");
    ok(&mut e, "GRANT CREATE ON DATABASE spg TO czr");
    ok(&mut e, "SET ROLE czr");
    ok(&mut e, "CREATE TABLE qs.x (a int)");
    ok(&mut e, "CREATE SCHEMA mine");
}

/// SPG's own tiers keep their meaning.
#[test]
fn a_tier_written_as_role_keeps_its_reach() {
    let mut e = as_user(setup(), "tiered");
    assert_eq!(one(&mut e, "SELECT count(*) FROM cz"), "1");
    assert_eq!(one(&mut e, "SELECT count(*) FROM qs.t"), "0");
}
