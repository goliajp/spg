//! 9.2.0 — `ADD COLUMN` and `ALTER COLUMN TYPE` resolve an enum, domain
//! or composite type as `CREATE TABLE` does.
//!
//! Only CREATE TABLE resolved a type name the parser did not know. ADD
//! COLUMN kept the text placeholder: a missing type was accepted, and a
//! domain column stayed text underneath, so every later write to the
//! table failed with `expected TEXT, got INT`. ALTER COLUMN TYPE to an
//! enum or domain produced a text or integer column, and changing an enum
//! column to text left it an enum.

use spg_engine::{Engine, QueryResult};

/// `CODE message`, with a HINT after ` | ` when there is one.
fn err(e: &mut Engine, sql: &str) -> String {
    let err = e.execute(sql).expect_err(sql);
    let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
    let msg = msg.strip_prefix("unsupported: ").unwrap_or(&msg);
    let (main, _, hint) = spg_engine::sqlstate::split_detail_and_hint(msg);
    match hint {
        Some(h) => format!("{code} {main} | {h}"),
        None => format!("{code} {main}"),
    }
}

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}")) {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
            .collect::<Vec<_>>()
            .join(","),
        other => panic!("{sql}: {other:?}"),
    }
}

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}"));
}

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TYPE mood AS ENUM ('sad', 'ok')",
        "CREATE DOMAIN pos AS int CHECK (VALUE > 0)",
        "CREATE TABLE t (id int)",
        "INSERT INTO t VALUES (1)",
    ] {
        ok(&mut e, sql);
    }
    e
}

#[test]
fn add_column_resolves_the_declared_type() {
    let mut e = engine();
    assert_eq!(
        err(&mut e, "ALTER TABLE t ADD COLUMN bad nosuchtype"),
        "42704 type \"nosuchtype\" does not exist"
    );
    ok(&mut e, "ALTER TABLE t ADD COLUMN m mood DEFAULT 'ok'");
    ok(&mut e, "ALTER TABLE t ADD COLUMN d pos DEFAULT 5");
    assert_eq!(
        one(
            &mut e,
            "SELECT pg_typeof(m)::text || ' ' || pg_typeof(d)::text FROM t"
        ),
        "mood pos"
    );
    ok(&mut e, "INSERT INTO t (id, d) VALUES (2, 7)");
    assert_eq!(
        err(&mut e, "INSERT INTO t (id, d) VALUES (3, -1)"),
        "23514 value for domain pos violates check constraint \"pos_check\""
    );
    assert_eq!(
        err(&mut e, "INSERT INTO t (id, m) VALUES (3, 'happy')"),
        "22P02 invalid input value for enum mood: \"happy\""
    );
    assert_eq!(one(&mut e, "SELECT d FROM t ORDER BY id"), "5,7");
}

#[test]
fn alter_column_type_takes_an_enum_or_domain_and_checks_the_rows() {
    let mut e = engine();
    ok(&mut e, "ALTER TABLE t ADD COLUMN s text");
    assert_eq!(
        err(&mut e, "ALTER TABLE t ALTER COLUMN s TYPE mood"),
        "42804 column \"s\" cannot be cast automatically to type mood | You might need to specify \"USING s::mood\"."
    );
    ok(&mut e, "ALTER TABLE t ALTER COLUMN s TYPE mood USING 'sad'");
    assert_eq!(one(&mut e, "SELECT pg_typeof(s)::text FROM t"), "mood");
    assert_eq!(
        err(&mut e, "INSERT INTO t (id, s) VALUES (2, 'happy')"),
        "22P02 invalid input value for enum mood: \"happy\""
    );
    // Back to text, and it is text again.
    ok(&mut e, "ALTER TABLE t ALTER COLUMN s TYPE text");
    ok(&mut e, "INSERT INTO t (id, s) VALUES (2, 'happy')");
    assert_eq!(
        one(&mut e, "SELECT pg_typeof(s)::text FROM t LIMIT 1"),
        "text"
    );
    ok(&mut e, "INSERT INTO t (id) VALUES (-4)");
    assert_eq!(
        err(&mut e, "ALTER TABLE t ALTER COLUMN id TYPE pos"),
        "23514 value for domain pos violates check constraint \"pos_check\""
    );
    ok(&mut e, "DELETE FROM t WHERE id < 0");
    ok(&mut e, "ALTER TABLE t ALTER COLUMN id TYPE pos");
    assert_eq!(
        one(&mut e, "SELECT pg_typeof(id)::text FROM t LIMIT 1"),
        "pos"
    );
    assert_eq!(
        err(&mut e, "INSERT INTO t (id) VALUES (0)"),
        "23514 value for domain pos violates check constraint \"pos_check\""
    );
}
