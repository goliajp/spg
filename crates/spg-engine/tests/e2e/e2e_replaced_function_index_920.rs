//! Replacing a function an expression index calls rebuilds the index in
//! the replacing transaction. SPG kept the old keys, so a seek found no
//! row at all (the row an old key led to failed the recheck under the new
//! body); PostgreSQL 18.6 keeps them too and answers by the old keys
//! whenever its plan reads the index. A unique index the new body gives a
//! repeated key refuses the replacement, as REINDEX refuses it.

use spg_engine::error_fields::WireError;
use spg_engine::{Engine, QueryResult};

fn ints(e: &mut Engine, sql: &str) -> Vec<i64> {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| match &r.values[0] {
                spg_storage::Value::Int(v) => i64::from(*v),
                spg_storage::Value::BigInt(v) => *v,
                other => panic!("{sql}: expected an integer, got {other:?}"),
            })
            .collect(),
        other => panic!("{sql}: expected Rows, got {other:?}"),
    }
}

fn run(e: &mut Engine, sql: &str) {
    e.execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
}

fn indexed(e: &mut Engine) {
    run(
        e,
        "CREATE FUNCTION rq(x int) RETURNS int LANGUAGE sql IMMUTABLE AS 'select x + 1'",
    );
    run(e, "CREATE TABLE t (a int)");
    run(e, "INSERT INTO t SELECT g FROM generate_series(1, 2000) g");
    run(e, "CREATE INDEX tq ON t (rq(a))");
}

#[test]
fn a_seek_answers_by_the_new_body() {
    let mut e = Engine::new();
    indexed(&mut e);
    run(
        &mut e,
        "CREATE OR REPLACE FUNCTION rq(x int) RETURNS int LANGUAGE sql IMMUTABLE AS 'select x + 100'",
    );
    assert_eq!(ints(&mut e, "SELECT a FROM t WHERE rq(a) = 101"), [1]);
    assert_eq!(ints(&mut e, "SELECT count(*) FROM t WHERE rq(a) = 2"), [0]);
    assert_eq!(ints(&mut e, "SELECT rq(a) FROM t WHERE rq(a) = 150"), [150]);
    // rolled back, the old body and its keys are back
    run(&mut e, "BEGIN");
    run(
        &mut e,
        "CREATE OR REPLACE FUNCTION rq(x int) RETURNS int LANGUAGE sql IMMUTABLE AS 'select x + 7'",
    );
    assert_eq!(ints(&mut e, "SELECT a FROM t WHERE rq(a) = 8"), [1]);
    run(&mut e, "ROLLBACK");
    assert_eq!(ints(&mut e, "SELECT a FROM t WHERE rq(a) = 101"), [1]);
}

#[test]
fn a_function_called_through_another_rebuilds_the_index() {
    let mut e = Engine::new();
    run(
        &mut e,
        "CREATE FUNCTION inner1(x int) RETURNS int LANGUAGE plpgsql IMMUTABLE \
         AS $$ begin return x * 2; end $$",
    );
    run(
        &mut e,
        "CREATE FUNCTION outer1(x int) RETURNS int LANGUAGE sql IMMUTABLE \
         AS 'select public.inner1(x) + 1'",
    );
    run(&mut e, "CREATE TABLE w (a int)");
    run(
        &mut e,
        "INSERT INTO w SELECT g FROM generate_series(1, 500) g",
    );
    run(&mut e, "CREATE INDEX wi ON w (outer1(a))");
    run(
        &mut e,
        "CREATE OR REPLACE FUNCTION inner1(x int) RETURNS int LANGUAGE plpgsql IMMUTABLE \
         AS $$ begin return x * 3; end $$",
    );
    assert_eq!(ints(&mut e, "SELECT a FROM w WHERE outer1(a) = 31"), [10]);
    assert_eq!(
        ints(&mut e, "SELECT count(*) FROM w WHERE outer1(a) = 21"),
        [0]
    );
}

#[test]
fn a_unique_index_refuses_a_body_that_repeats_a_key() {
    let mut e = Engine::new();
    run(
        &mut e,
        "CREATE FUNCTION uq(x int) RETURNS int LANGUAGE sql IMMUTABLE AS 'select x'",
    );
    run(&mut e, "CREATE TABLE u (a int)");
    run(&mut e, "INSERT INTO u VALUES (1), (2)");
    run(&mut e, "CREATE UNIQUE INDEX uu ON u (uq(a))");
    let err = e
        .execute(
            "CREATE OR REPLACE FUNCTION uq(x int) RETURNS int LANGUAGE sql IMMUTABLE AS 'select 0'",
        )
        .expect_err("a repeated key in a unique index");
    let w = WireError::of(&err);
    assert_eq!(
        (w.sqlstate.as_str(), w.message.as_str(), w.detail.as_deref()),
        (
            "23505",
            "could not create unique index \"uu\"",
            Some("Key (uq(a))=(0) is duplicated."),
        )
    );
    // the old body stays, and with it the keys an insert is checked by
    run(&mut e, "INSERT INTO u VALUES (3)");
    assert_eq!(ints(&mut e, "SELECT a FROM u WHERE uq(a) = 3"), [3]);
    // a row this transaction deleted repeats no key
    run(&mut e, "BEGIN");
    run(&mut e, "DELETE FROM u WHERE a <> 1");
    run(
        &mut e,
        "CREATE OR REPLACE FUNCTION uq(x int) RETURNS int LANGUAGE sql IMMUTABLE AS 'select 0'",
    );
    assert_eq!(ints(&mut e, "SELECT a FROM u WHERE uq(a) = 0"), [1]);
    run(&mut e, "COMMIT");
}

#[test]
fn a_function_in_a_later_key_is_checked_too() {
    let mut e = Engine::new();
    run(
        &mut e,
        "CREATE FUNCTION rq(x int) RETURNS int LANGUAGE sql IMMUTABLE AS 'select x + 1'",
    );
    run(&mut e, "CREATE TABLE t (a int, b int)");
    run(
        &mut e,
        "INSERT INTO t SELECT g, g % 7 FROM generate_series(1, 2000) g",
    );
    run(&mut e, "CREATE UNIQUE INDEX tu ON t (b, rq(a))");
    run(
        &mut e,
        "CREATE OR REPLACE FUNCTION rq(x int) RETURNS int LANGUAGE sql IMMUTABLE AS 'select x + 100'",
    );
    assert_eq!(
        ints(&mut e, "SELECT a FROM t WHERE b = 1 AND rq(a) = 101"),
        [1]
    );
    let err = e
        .execute(
            "CREATE OR REPLACE FUNCTION rq(x int) RETURNS int LANGUAGE sql IMMUTABLE AS 'select 0'",
        )
        .expect_err("a repeated key in a unique index");
    let w = WireError::of(&err);
    assert_eq!(
        (w.sqlstate.as_str(), w.detail.as_deref()),
        ("23505", Some("Key (b, rq(a))=(1, 0) is duplicated."))
    );
    let err = e
        .execute("INSERT INTO t VALUES (1, 1)")
        .expect_err("the key the new body gives");
    assert_eq!(
        WireError::of(&err).detail.as_deref(),
        Some("Key (b, rq(a))=(1, 101) already exists.")
    );
}
