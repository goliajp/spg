//! 9.2.0 — DDL refuses an expression naming a column or a function that
//! does not exist, as PostgreSQL 18.6 does when the DDL runs.
//!
//! SPG stored CHECK, DEFAULT, generated, index, policy and domain
//! expressions unread: `CHECK (nosuchcol > 0)` was accepted, and the table
//! could then take no row. Sentences and codes measured against PG 18.6.

use spg_engine::Engine;

fn err(e: &mut Engine, sql: &str) -> String {
    let err = e.execute(sql).expect_err(sql);
    let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
    let msg = msg
        .strip_prefix("eval: type mismatch: ")
        .or_else(|| msg.strip_prefix("unsupported: "))
        .or_else(|| msg.strip_prefix("parse: "))
        .unwrap_or(&msg);
    format!("{code} {msg}")
}

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}"));
}

#[test]
fn stored_expressions_must_name_what_exists() {
    let mut e = Engine::new();
    ok(&mut e, "CREATE TABLE t (a int, v text)");
    let col = "42703 column \"nosuchcol\" does not exist";
    let func0 = "42883 function nosuchfn() does not exist\nHINT:  No function matches the given name and argument types. You might need to add explicit type casts.";
    let func1 = "42883 function nosuchfn(integer) does not exist\nHINT:  No function matches the given name and argument types. You might need to add explicit type casts.";
    for (sql, want) in [
        ("CREATE TABLE x (a int CHECK (nosuchcol > 0))", col),
        ("CREATE TABLE x (a int DEFAULT nosuchfn())", func0),
        (
            "CREATE TABLE x (a int, b int GENERATED ALWAYS AS (nosuchcol + 1) STORED)",
            col,
        ),
        (
            "CREATE TABLE x (a int, CONSTRAINT c CHECK (a > nosuchfn()))",
            func0,
        ),
        ("ALTER TABLE t ADD CHECK (nosuchcol > 0)", col),
        ("ALTER TABLE t ALTER COLUMN a SET DEFAULT nosuchfn()", func0),
        (
            "ALTER TABLE t ALTER COLUMN a SET DEFAULT a",
            "0A000 cannot use column reference in DEFAULT expression",
        ),
        (
            "ALTER TABLE t ADD COLUMN c int GENERATED ALWAYS AS (nosuchcol + 1) STORED",
            col,
        ),
        ("ALTER TABLE t ADD COLUMN d int DEFAULT nosuchfn()", func0),
        ("CREATE INDEX ON t (a) WHERE nosuchcol > 0", col),
        ("CREATE INDEX ON t (nosuchfn(a))", func1),
        ("CREATE POLICY p ON t USING (nosuchcol > 0)", col),
        ("CREATE POLICY p ON t WITH CHECK (nosuchfn(a))", func1),
        ("CREATE DOMAIN d AS int CHECK (nosuchfn(VALUE))", func1),
    ] {
        assert_eq!(err(&mut e, sql), want, "{sql}");
    }
    // What does exist is taken.
    for sql in [
        "CREATE SEQUENCE s",
        "CREATE TABLE y (a int CHECK (a > 0) DEFAULT nextval('s'), b int GENERATED ALWAYS AS (a + 1) STORED, \
         c timestamptz DEFAULT now(), d text DEFAULT current_user, CHECK (a < 1000))",
        "ALTER TABLE t ADD CHECK (a > 0 AND length(v) < 100)",
        "ALTER TABLE t ALTER COLUMN v SET DEFAULT upper('x')",
        "CREATE INDEX ON t (lower(v)) WHERE a > 0",
        "CREATE POLICY p ON t USING (v = current_user)",
        "CREATE DOMAIN d AS int CHECK (VALUE > 0)",
        "INSERT INTO y (a) VALUES (5)",
    ] {
        ok(&mut e, sql);
    }
}

#[test]
fn a_function_names_types_that_exist() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "CREATE FUNCTION f() RETURNS nosuchtype LANGUAGE sql AS 'SELECT 1'",
            "42704 type \"nosuchtype\" does not exist",
        ),
        (
            "CREATE FUNCTION f(nosuchtype) RETURNS int LANGUAGE sql AS 'SELECT 1'",
            "42704 type nosuchtype does not exist",
        ),
        (
            "CREATE FUNCTION f() RETURNS SETOF nosuchtype LANGUAGE sql AS 'SELECT 1'",
            "42704 type \"nosuchtype\" does not exist",
        ),
    ] {
        assert_eq!(err(&mut e, sql), want, "{sql}");
    }
    for sql in [
        "CREATE TYPE mood AS ENUM ('ok')",
        "CREATE TABLE t (a int)",
        "CREATE FUNCTION f1(mood) RETURNS mood LANGUAGE sql AS 'SELECT $1'",
        "CREATE FUNCTION f2() RETURNS SETOF t LANGUAGE sql AS 'SELECT * FROM t'",
        "CREATE FUNCTION f3(anyelement) RETURNS anyelement LANGUAGE sql AS 'SELECT $1'",
        "CREATE FUNCTION f4() RETURNS TABLE (x int) LANGUAGE sql AS 'SELECT 1'",
        "CREATE FUNCTION f5() RETURNS int[] LANGUAGE sql AS 'SELECT ARRAY[1]'",
        "CREATE FUNCTION f6(a int[3], b double precision, c mood[][]) RETURNS void LANGUAGE sql AS 'SELECT 1'",
    ] {
        ok(&mut e, sql);
    }
}

#[test]
fn drop_routine_answers_as_postgres() {
    let mut e = Engine::new();
    ok(
        &mut e,
        "CREATE FUNCTION dfx(int) RETURNS int LANGUAGE sql AS 'SELECT 1'",
    );
    for (sql, want) in [
        (
            "DROP PROCEDURE nosuch_p",
            "42883 could not find a procedure named \"nosuch_p\"",
        ),
        (
            "DROP ROUTINE nosuch_r",
            "42883 could not find a function named \"nosuch_r\"",
        ),
        (
            "DROP FUNCTION nosuch_f",
            "42883 could not find a function named \"nosuch_f\"",
        ),
        (
            "DROP PROCEDURE dfx(int)",
            "42809 dfx(integer) is not a procedure",
        ),
        (
            "DROP PROCEDURE dfx",
            "42883 could not find a procedure named \"dfx\"",
        ),
        (
            "DROP FUNCTION nosuch_f(int, text)",
            "42883 function nosuch_f(integer, text) does not exist",
        ),
        // All or none.
        (
            "DROP FUNCTION dfx(int), nosuch_f()",
            "42883 function nosuch_f() does not exist",
        ),
    ] {
        assert_eq!(err(&mut e, sql), want, "{sql}");
    }
    ok(&mut e, "DROP FUNCTION IF EXISTS nosuch_f(int), nosuch_g");
    ok(
        &mut e,
        "CREATE FUNCTION dfy() RETURNS int LANGUAGE sql AS 'SELECT 1'",
    );
    ok(&mut e, "DROP ROUTINE dfx(int), dfy");
    assert!(err(&mut e, "DROP FUNCTION dfx(int)").contains("does not exist"));
}

#[test]
fn explain_plans_only_what_resolves() {
    let mut e = Engine::new();
    ok(&mut e, "CREATE TABLE t (a int)");
    assert_eq!(
        err(&mut e, "EXPLAIN SELECT * FROM nosuch_t"),
        "42P01 relation \"nosuch_t\" does not exist"
    );
    assert_eq!(
        err(&mut e, "EXPLAIN SELECT nosuchcol FROM t"),
        "42703 column \"nosuchcol\" does not exist"
    );
    ok(&mut e, "EXPLAIN SELECT a FROM t WHERE a > 0");
}

#[test]
fn a_sql_function_body_is_checked_when_the_function_is_made() {
    let mut e = Engine::new();
    ok(&mut e, "CREATE TABLE t (a int, b text)");
    for (sql, want) in [
        (
            "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT nosuchcol FROM t'",
            "42703 column \"nosuchcol\" does not exist",
        ),
        (
            "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT a FROM nosuch_t'",
            "42P01 relation \"nosuch_t\" does not exist",
        ),
        (
            "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT nosuchfn(1)'",
            "42883 function nosuchfn(integer) does not exist\nHINT:  No function matches the given name and argument types. You might need to add explicit type casts.",
        ),
        (
            "CREATE FUNCTION f() RETURNS void LANGUAGE sql AS 'INSERT INTO nosuch_t VALUES (1)'",
            "42P01 relation \"nosuch_t\" does not exist",
        ),
        (
            "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELEC 1'",
            "42601 syntax error at or near \"SELEC\"",
        ),
        // Analysed before any of it runs.
        (
            "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'CREATE TABLE n (x int); SELECT x FROM n'",
            "42P01 relation \"n\" does not exist",
        ),
        (
            "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT 1; SELECT nosuchcol FROM t'",
            "42703 column \"nosuchcol\" does not exist",
        ),
    ] {
        assert_eq!(err(&mut e, sql), want, "{sql}");
    }
    for sql in [
        "CREATE FUNCTION f3(x int) RETURNS int LANGUAGE sql AS 'SELECT x + a FROM t'",
        "CREATE FUNCTION f4(a int) RETURNS int LANGUAGE sql AS 'SELECT a FROM t'",
        "CREATE FUNCTION f5(int) RETURNS int LANGUAGE sql AS 'SELECT $1 + 1'",
        "SET check_function_bodies = off",
        "CREATE FUNCTION f6() RETURNS int LANGUAGE sql AS 'SELECT nosuchcol FROM nosuch_t'",
    ] {
        ok(&mut e, sql);
    }
}
