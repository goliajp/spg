//! 9.2.0 — an error inside a PL/pgSQL body reaches the caller as itself:
//! a failing `SELECT … INTO`, `FOR … IN SELECT`, `RETURN QUERY` or scalar
//! subquery with the query's own SQLSTATE and message, and a function's
//! `RAISE EXCEPTION` with P0001 or the code it names, which an outer
//! EXCEPTION clause then catches by condition name; a SQL function's query
//! error too. The CONTEXT line names a FOR or WHILE loop as PostgreSQL
//! 18.6 does. SPG wrapped them (`trigger function "h": RAISE EXCEPTION
//! "boom"`, 42883; `SELECT … INTO failed: storage: …`).

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_body_error_reaches_the_caller_unwrapped() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int)",
        "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS $$ DECLARE v int; \
         BEGIN SELECT 1/0 INTO v; RETURN v; END $$",
        "CREATE FUNCTION g() RETURNS int LANGUAGE plpgsql AS $$ DECLARE r record; \
         BEGIN FOR r IN SELECT zz FROM t LOOP END LOOP; RETURN 1; END $$",
        "CREATE FUNCTION h() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'boom'; END $$",
        "CREATE FUNCTION ce() RETURNS int LANGUAGE plpgsql AS $$ \
         BEGIN RAISE EXCEPTION 'bad value' USING ERRCODE = '22023'; END $$",
        "CREATE FUNCTION sf() RETURNS SETOF int LANGUAGE plpgsql AS $$ \
         BEGIN RETURN QUERY SELECT 1/0; END $$",
        "CREATE FUNCTION sr() RETURNS SETOF int LANGUAGE plpgsql AS $$ \
         BEGIN RETURN NEXT 1; RAISE EXCEPTION 'boom'; END $$",
        "CREATE FUNCTION rq() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN (SELECT 1/0); END $$",
        "CREATE FUNCTION mq() RETURNS int LANGUAGE plpgsql AS $$ DECLARE v int := 0; \
         BEGIN v := (SELECT 1/v); RETURN v; END $$",
        "CREATE FUNCTION mq2() RETURNS int LANGUAGE plpgsql AS $$ DECLARE v int; \
         BEGIN v := (SELECT nosuchfn()); RETURN v; END $$",
        "INSERT INTO t VALUES (0)",
        "CREATE TABLE u (a int PRIMARY KEY)",
        "INSERT INTO u VALUES (1)",
        "CREATE TABLE b (x int)",
        "CREATE FUNCTION mq3() RETURNS int LANGUAGE plpgsql AS $$ DECLARE v int := 1; \
         BEGIN v := (SELECT ce() + v); RETURN v; END $$",
        "CREATE FUNCTION s() RETURNS int LANGUAGE sql AS 'SELECT 1/a FROM t'",
    ] {
        ok(&mut s, sql);
    }
    for (sql, code, msg, at) in [
        (
            "DO $$ DECLARE v int; BEGIN SELECT a INTO v FROM nosuch; END $$",
            "42P01",
            "relation \"nosuch\" does not exist",
            "",
        ),
        (
            "DO $$ DECLARE r record; BEGIN FOR r IN SELECT 1/0 AS x LOOP END LOOP; END $$",
            "22012",
            "division by zero",
            "line 1 at FOR over SELECT rows",
        ),
        (
            "DO $$ BEGIN FOR i IN 1..1/0 LOOP END LOOP; END $$",
            "22012",
            "division by zero",
            "line 1 at FOR with integer loop variable",
        ),
        (
            "DO $$ BEGIN WHILE 1/0 = 1 LOOP END LOOP; END $$",
            "22012",
            "division by zero",
            "line 1 at WHILE",
        ),
        ("SELECT f()", "22012", "division by zero", ""),
        ("SELECT g()", "42703", "column \"zz\" does not exist", ""),
        ("SELECT h()", "P0001", "boom", ""),
        ("SELECT ce()", "22023", "bad value", ""),
        ("SELECT * FROM sf()", "22012", "division by zero", ""),
        ("SELECT * FROM sr()", "P0001", "boom", ""),
        ("SELECT rq()", "22012", "division by zero", ""),
        ("SELECT s()", "22012", "division by zero", ""),
        ("SELECT mq()", "22012", "division by zero", ""),
        ("SELECT mq3()", "22023", "bad value", ""),
        (
            "DO $$ DECLARE v int := 1; BEGIN v := (SELECT ce() + v); END $$",
            "22023",
            "bad value",
            "line 1 at assignment",
        ),
        (
            "DO $$ DECLARE v int := 0; BEGIN v := (SELECT 1/v); END $$",
            "22012",
            "division by zero",
            "line 1 at assignment",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
        let context = field(&e.body, b'W').unwrap_or_default();
        assert!(context.ends_with(at), "{sql}: {context}");
    }
    // the query's HINT comes along
    for sql in [
        "DO $$ DECLARE v int; BEGIN SELECT nosuchfn() INTO v; END $$",
        "DO $$ DECLARE r record; BEGIN FOR r IN SELECT nosuchfn() LOOP END LOOP; END $$",
        "DO $$ DECLARE v int := 1; BEGIN v := (SELECT nosuchfn() + v); END $$",
        "SELECT mq2()",
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42883"), "{sql}");
        let hint = "No function matches the given name and argument types. \
                    You might need to add explicit type casts.";
        assert_eq!(field(&e.body, b'H').as_deref(), Some(hint), "{sql}");
    }
    for (sql, want) in [
        (
            "DO $$ DECLARE v int; BEGIN SELECT a INTO v FROM nosuch; \
             EXCEPTION WHEN undefined_table THEN RAISE NOTICE 'caught %', SQLERRM; END $$",
            "caught relation \"nosuch\" does not exist",
        ),
        (
            "DO $$ DECLARE r record; BEGIN FOR r IN SELECT zz FROM t LOOP END LOOP; \
             EXCEPTION WHEN undefined_column THEN RAISE NOTICE 'caught %', SQLSTATE; END $$",
            "caught 42703",
        ),
        (
            "DO $$ DECLARE v int := 1; BEGIN v := (SELECT nosuchfn() + v); \
             EXCEPTION WHEN undefined_function THEN RAISE NOTICE '%', SQLERRM; END $$",
            "function nosuchfn() does not exist",
        ),
        // SQLERRM is the primary message, without the DETAIL
        (
            "DO $$ BEGIN INSERT INTO u VALUES (1); \
             EXCEPTION WHEN unique_violation THEN RAISE NOTICE '%', SQLERRM; END $$",
            "duplicate key value violates unique constraint \"u_pkey\"",
        ),
        (
            "DO $$ BEGIN CREATE VIEW vv WITH (check_option = bad) AS SELECT * FROM b; \
             EXCEPTION WHEN invalid_parameter_value THEN RAISE NOTICE '%', SQLERRM; END $$",
            "invalid value for enum option \"check_option\": bad",
        ),
        (
            "DO $$ BEGIN PERFORM h(); \
             EXCEPTION WHEN raise_exception THEN RAISE NOTICE 'caught %', SQLERRM; END $$",
            "caught boom",
        ),
    ] {
        let msgs = query(&mut s, sql);
        assert!(msgs.iter().all(|m| m.ty != b'E'), "{sql}");
        // the whole of SQLERRM is the notice's message: no DETAIL rides on it
        let notes: Vec<(Option<String>, Option<String>)> = msgs
            .iter()
            .filter(|m| m.ty == b'N')
            .map(|m| (field(&m.body, b'M'), field(&m.body, b'D')))
            .collect();
        assert_eq!(notes, [(Some(want.to_string()), None)], "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
