//! A side of AND or OR that a constant decides is still analysed: PostgreSQL
//! 18.6 raises every error of its parse analysis in it (an enum label, a
//! string an integer column cannot read, a column or function or operator
//! that does not exist, a non-boolean operand, an ambiguous name, a missing
//! relation, an aggregate in WHERE), and only skips what would fail while
//! running. SPG folded `WHERE m = 'nope' AND false` to `false` before its
//! checks ran and answered no rows. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')",
        "CREATE TABLE te (m mood)",
        "INSERT INTO te VALUES ('sad')",
        "CREATE TABLE ti (i int, a int, b int)",
        "INSERT INTO ti VALUES (1, 1, 0)",
        "CREATE TABLE tj (i int, k int)",
        "INSERT INTO tj VALUES (1, 2)",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    e
}

/// Each refused predicate `p` beside a constant that decides it, in every
/// place a constant is folded.
fn spellings(p: &str, from: &str) -> Vec<String> {
    vec![
        format!("SELECT * FROM {from} WHERE {p} AND false"),
        format!("SELECT * FROM {from} WHERE false AND {p}"),
        format!("SELECT * FROM {from} WHERE {p} OR true"),
        format!("SELECT * FROM {from} WHERE {p} AND NULL"),
        format!("SELECT {p} AND false FROM {from}"),
        format!("EXPLAIN SELECT * FROM {from} WHERE {p} AND false"),
    ]
}

fn assert_refused(e: &mut Engine, sql: &str, want: &str) {
    // the wire sends the message without the engine's kind
    let got = run(e, sql).replace("unsupported: ", "");
    assert!(got.starts_with(want), "{sql}\n  want {want}\n  got  {got}");
}

const ENUM: &str = "ERROR:  22P02: invalid input value for enum mood: \"nope\"";
const INT: &str = "ERROR:  22P02: invalid input syntax for type integer: \"abc\"";
const COLUMN: &str = "ERROR:  42703: column \"nosuch\" does not exist";
const FUNCTION: &str = "ERROR:  42883: function nofunc(integer) does not exist";
const OPERATOR: &str = "ERROR:  42883: operator does not exist: integer = boolean";
const AMBIGUOUS: &str = "ERROR:  42702: column reference \"i\" is ambiguous";
const RELATION: &str = "ERROR:  42P01: relation \"nosuchtab\" does not exist";
const AGGREGATE: &str = "ERROR:  42803: aggregate functions are not allowed in WHERE";

#[test]
fn a_decided_side_is_analysed_in_a_select() {
    let mut e = engine();
    for (p, from, want) in [
        ("m = 'nope'", "te", ENUM),
        ("i = 'abc'", "ti", INT),
        ("nosuch = 1", "ti", COLUMN),
        ("nofunc(i) = 1", "ti", FUNCTION),
        ("i = true", "ti", OPERATOR),
        ("i = 1", "ti JOIN tj ON true", AMBIGUOUS),
        ("i IN (SELECT x FROM nosuchtab)", "ti", RELATION),
    ] {
        for sql in spellings(p, from) {
            assert_refused(&mut e, &sql, want);
        }
    }
    for sql in [
        "SELECT * FROM ti WHERE i AND false",
        "SELECT * FROM ti WHERE false AND i",
        "SELECT i AND false FROM ti",
    ] {
        assert_refused(
            &mut e,
            sql,
            "ERROR:  42804: argument of AND must be type boolean, not type integer",
        );
    }
    assert_refused(
        &mut e,
        "SELECT * FROM ti WHERE i OR true",
        "ERROR:  42804: argument of OR must be type boolean, not type integer",
    );
    for sql in [
        "SELECT * FROM ti WHERE EXISTS (SELECT 1 FROM nosuchtab) AND false",
        "SELECT * FROM ti WHERE false AND EXISTS (SELECT 1 FROM nosuchtab)",
        "SELECT * FROM ti WHERE (SELECT 1 FROM nosuchtab) = 1 AND false",
    ] {
        assert_refused(&mut e, sql, RELATION);
    }
    for sql in [
        "SELECT * FROM ti WHERE count(*) > 0 AND false",
        "SELECT * FROM ti WHERE false AND count(*) > 0",
        "SELECT * FROM ti WHERE count(*) > 0 OR true",
    ] {
        assert_refused(&mut e, sql, AGGREGATE);
    }
}

#[test]
fn a_decided_side_is_analysed_in_a_join_and_a_write() {
    let mut e = engine();
    for (on, want) in [
        ("te JOIN ti ON m = 'nope'", ENUM),
        ("ti JOIN tj ON ti.i = 'abc'", INT),
        ("ti JOIN tj ON nosuch = 1", COLUMN),
        ("ti JOIN tj ON nofunc(ti.i) = 1", FUNCTION),
        ("ti JOIN tj ON ti.i = true", OPERATOR),
        ("ti JOIN tj ON i = 1", AMBIGUOUS),
        ("ti JOIN tj ON ti.i IN (SELECT x FROM nosuchtab)", RELATION),
    ] {
        assert_refused(&mut e, &format!("SELECT * FROM {on} AND false"), want);
        assert_refused(&mut e, &format!("SELECT * FROM {on} OR true"), want);
    }
    assert_refused(
        &mut e,
        "SELECT * FROM ti JOIN tj ON count(*) > 0 AND false",
        "ERROR:  42803: aggregate functions are not allowed in JOIN conditions",
    );
    for (p, t, want) in [
        ("m = 'nope'", "te", ENUM),
        ("i = 'abc'", "ti", INT),
        ("nosuch = 1", "ti", COLUMN),
        ("nofunc(i) = 1", "ti", FUNCTION),
        ("i = true", "ti", OPERATOR),
        ("i IN (SELECT x FROM nosuchtab)", "ti", RELATION),
    ] {
        let set = if t == "te" { "m = 'ok'" } else { "a = 2" };
        assert_refused(
            &mut e,
            &format!("UPDATE {t} SET {set} WHERE {p} AND false"),
            want,
        );
        assert_refused(
            &mut e,
            &format!("DELETE FROM {t} WHERE {p} AND false"),
            want,
        );
    }
    for sql in [
        "UPDATE ti SET a = 2 WHERE count(*) > 0 AND false",
        "DELETE FROM ti WHERE count(*) > 0 AND false",
    ] {
        assert_refused(&mut e, sql, AGGREGATE);
    }
    assert_eq!(run(&mut e, "SELECT * FROM te"), "sad");
    assert_eq!(run(&mut e, "SELECT * FROM ti"), "1|1|0");
}

#[test]
fn a_decided_side_is_analysed_when_a_parameter_decides_it() {
    let mut e = engine();
    for _ in 0..2 {
        let stmt = e
            .prepare("SELECT * FROM te WHERE m = 'nope' AND $1")
            .unwrap();
        let got = e.execute_prepared(stmt, &[Value::Bool(false)]);
        let err = got.expect_err("the label is refused");
        let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
        assert_eq!(code, "22P02", "{msg}");
        assert!(msg.contains("invalid input value for enum mood"), "{msg}");
    }
    // the plan cache keeps the statement that refused, and refuses again
    for _ in 0..2 {
        assert_refused(&mut e, "SELECT * FROM te WHERE m = 'nope' AND false", ENUM);
    }
}

#[test]
fn what_fails_only_while_running_is_still_not_run() {
    let mut e = engine();
    for (sql, want) in [
        ("SELECT * FROM ti WHERE a / b > 0 AND false", ""),
        ("SELECT * FROM ti WHERE false AND a / b > 0", ""),
        ("SELECT * FROM ti WHERE a / b > 0 OR true", "1|1|0"),
        ("SELECT a / b > 0 AND false FROM ti", "f"),
        ("SELECT * FROM ti JOIN tj ON ti.a / ti.b > 0 AND false", ""),
        ("UPDATE ti SET a = 2 WHERE a / b > 0 AND false", ""),
        ("DELETE FROM ti WHERE a / b > 0 AND false", ""),
        ("SELECT * FROM ti", "1|1|0"),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    let stmt = e
        .prepare("SELECT * FROM ti WHERE a / b > 0 AND $1")
        .unwrap();
    let got = e.execute_prepared(stmt, &[Value::Bool(false)]).unwrap();
    let QueryResult::Rows { rows, .. } = got else {
        panic!("no rows");
    };
    assert_eq!(rows.len(), 0);
}
