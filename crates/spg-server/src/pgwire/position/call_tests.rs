//! Where a refused call of a built-in is placed: the first call in the
//! text that, as the client wrote it, is refused with the same message.

use spg_engine::EngineError;
use spg_engine::eval::EvalError;
use spg_sql::ast::{SelectItem, Statement};
use spg_sql::element_position::Element;

use super::raw_error_position;

/// The engine's refusal of `call`, parsed through the public parser.
fn refusal(call: &str) -> EngineError {
    let Ok(Statement::Select(s)) = spg_sql::parser::parse_statement(&format!("SELECT {call}"))
    else {
        panic!("{call}: not a select");
    };
    let Some(SelectItem::Expr { expr, .. }) = s.items.first() else {
        panic!("{call}: no item");
    };
    EngineError::Eval(spg_engine::written_call_refusal(expr).expect(call))
}

fn located(word: &str, inner: EngineError) -> EngineError {
    EngineError::Located {
        at: Element::Call {
            word: word.into(),
            nth: 0,
        },
        inner: Box::new(inner),
    }
}

// (statement, the name, the call refused, PostgreSQL 18.6's position)
const CASES: &[(&str, &str, &str, usize)] = &[
    (
        "WITH q AS (SELECT upper('x')) SELECT upper(now())",
        "upper",
        "upper(now())",
        38,
    ),
    (
        "WITH q AS (SELECT abs('1')) SELECT abs('q'::text)",
        "abs",
        "abs('q'::text)",
        36,
    ),
    (
        "WITH q AS (SELECT substr('abc', 2)) SELECT substr(1, 2)",
        "substr",
        "substr(1, 2)",
        44,
    ),
    (
        "WITH q AS (SELECT md5('x')) SELECT md5(5)",
        "md5",
        "md5(5)",
        36,
    ),
    (
        "WITH q AS (SELECT lower('X')) SELECT lower(true)",
        "lower",
        "lower(true)",
        38,
    ),
    (
        "WITH q AS (SELECT upper('x')) SELECT upper(current_date)",
        "upper",
        "upper(current_date)",
        38,
    ),
    (
        "WITH q AS (SELECT length('2026-12-22')) SELECT length(current_date)",
        "length",
        "length(current_date)",
        48,
    ),
    (
        "SELECT upper('x'), upper(now())",
        "upper",
        "upper(now())",
        20,
    ),
    (
        "WITH q AS (SELECT upper('x')) SELECT upper(current_timestamp)",
        "upper",
        "upper(current_timestamp)",
        38,
    ),
    (
        "WITH q AS (SELECT upper('x')) SELECT upper(now()) FROM ej",
        "upper",
        "upper(now())",
        38,
    ),
    (
        "WITH q AS (SELECT length('x')) SELECT length(CAST(7 AS int))",
        "length",
        "length(CAST(7 AS int))",
        39,
    ),
    // unfolded, `localtimestamp` is judged `timestamp with time zone`
    (
        "WITH q AS (SELECT upper('x')) SELECT upper(localtimestamp)",
        "upper",
        "upper(localtimestamp)",
        38,
    ),
    (
        "WITH q AS (SELECT upper('x')) SELECT upper(DATE '2026-01-01')",
        "upper",
        "upper(DATE '2026-01-01')",
        38,
    ),
];

#[test]
fn a_call_is_found_as_the_client_wrote_it() {
    for (sql, word, call, p) in CASES {
        let e = located(word, refusal(call));
        assert_eq!(raw_error_position(&e, sql), Some(*p), "{sql}");
    }
    assert_eq!(CASES.len(), 13);
}

#[test]
fn an_unfound_call_is_placed_as_its_error_alone() {
    let sql = "WITH q AS (SELECT length('x')) SELECT length(1 + 1)";
    let e = located("length", refusal("length(7)"));
    let alone = raw_error_position(&refusal("length(7)"), sql);
    assert_eq!(raw_error_position(&e, sql), alone);
    assert_eq!(alone, Some(19));
}

#[test]
fn a_refusal_the_evaluator_raised_is_found_as_written() {
    for (sql, call, p) in [
        (
            "WITH q AS (SELECT length('x')) UPDATE vt SET w = length(7)",
            "length(7)",
            50,
        ),
        (
            "WITH q AS (SELECT upper('x')) UPDATE vt SET w = upper(now())",
            "upper(now())",
            49,
        ),
        (
            "SELECT length('x') FROM ej UNION ALL SELECT length(7) FROM ej",
            "length(7)",
            45,
        ),
        // no call as written is refused so: the first word of the name
        (
            "WITH q AS (SELECT length('x')) SELECT length(1 + 1)",
            "length(7)",
            19,
        ),
    ] {
        assert_eq!(raw_error_position(&refusal(call), sql), Some(p), "{sql}");
    }
}

/// The engine's refusal of a call of `word` in statement `statement` of a
/// body, some name in it hidden, or its routine's name a relation's.
fn in_body(
    word: &str,
    nth: usize,
    statement: usize,
    hidden: &[&str],
    qualified: bool,
    inner: EngineError,
) -> EngineError {
    EngineError::Located {
        at: Element::BodyCall {
            word: word.into(),
            nth,
            statement,
            hidden: hidden.iter().map(|h| h.to_string()).collect(),
            qualified,
        },
        inner: Box::new(inner),
    }
}

fn of_word(word: &str) -> EngineError {
    match word {
        "length" => refusal("length(7)"),
        "lpad" => refusal("lpad(5, 20)"),
        "upper" => refusal("upper(now())"),
        _ => EngineError::Eval(EvalError::TypeMismatch {
            detail: format!("function {word}(integer) does not exist"),
        }),
    }
}

// (statement, the name, which statement of the body, hidden, qualified,
// PostgreSQL 18.6's position)
const IN_BODY: &[(&str, &str, usize, &[&str], bool, usize)] = &[
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length('x'); SELECT length(n); END",
        "length",
        1,
        &[],
        true,
        91,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN length('x') + (SELECT length(n))",
        "length",
        0,
        &[],
        true,
        80,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN (SELECT length('x')) + length(n)",
        "length",
        0,
        &[],
        true,
        81,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN length('x') + length(n)",
        "length",
        0,
        &[],
        true,
        72,
    ),
    (
        "CREATE FUNCTION lpad(n int, w text DEFAULT lpad('x', 2)) RETURNS text LANGUAGE sql RETURN lpad(n, 20)",
        "lpad",
        0,
        &[],
        true,
        91,
    ),
    (
        "CREATE FUNCTION lpad(n int, w int) RETURNS text LANGUAGE sql BEGIN ATOMIC SELECT lpad('x', 2); SELECT lpad(n, 20); END",
        "lpad",
        1,
        &[],
        true,
        103,
    ),
    (
        "CREATE FUNCTION f(n int, w int DEFAULT length('x')) RETURNS int LANGUAGE sql RETURN length(n)",
        "length",
        0,
        &[],
        true,
        85,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length('a'); SELECT length('b'); SELECT length(n); END",
        "length",
        2,
        &[],
        true,
        111,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT (SELECT length('a')); SELECT length('b') + (SELECT length(n)); END",
        "length",
        1,
        &[],
        true,
        122,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN length('x') + length($1)",
        "length",
        0,
        &[],
        true,
        72,
    ),
    (
        "CREATE FUNCTION lpad(n int, w text DEFAULT lpad('x', 2)) RETURNS text LANGUAGE sql BEGIN ATOMIC SELECT lpad('y', 3); SELECT lpad(n, 20); END",
        "lpad",
        1,
        &[],
        true,
        125,
    ),
    (
        "CREATE FUNCTION f(n int, m int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length(n) FROM t; SELECT length(m); END",
        "length",
        1,
        &[],
        true,
        103,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length(n) FROM t; SELECT length(n); END",
        "length",
        1,
        &[],
        true,
        96,
    ),
    (
        "CREATE FUNCTION f(n int, m int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length(n) + length(m) FROM t; END",
        "length",
        0,
        &["n"],
        true,
        90,
    ),
    (
        "CREATE FUNCTION g(n int) RETURNS bool LANGUAGE sql BEGIN ATOMIC SELECT p(true); SELECT p(n); END",
        "p",
        1,
        &[],
        true,
        88,
    ),
    (
        "CREATE FUNCTION g(n int) RETURNS bool LANGUAGE sql RETURN p(true) AND (SELECT p(n))",
        "p",
        0,
        &[],
        true,
        79,
    ),
    (
        "CREATE FUNCTION g(n int) RETURNS bool LANGUAGE sql RETURN p(true) AND p(n)",
        "p",
        0,
        &[],
        true,
        71,
    ),
    (
        "CREATE FUNCTION p(n int) RETURNS bool LANGUAGE sql RETURN p(true) AND p(n)",
        "p",
        0,
        &[],
        true,
        71,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN length('x') + length(f.n)",
        "length",
        0,
        &[],
        true,
        72,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length('x'); SELECT length('y') + (SELECT length(f.n)); END",
        "length",
        1,
        &[],
        true,
        113,
    ),
    (
        "CREATE FUNCTION f(n int, m int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length(f.n) + length(m) FROM f; END",
        "length",
        0,
        &["n"],
        false,
        92,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN length(n) + (SELECT length(n))",
        "length",
        0,
        &[],
        true,
        58,
    ),
    (
        "CREATE FUNCTION h(n int) RETURNS text LANGUAGE sql RETURN upper('x') || upper(now())",
        "upper",
        0,
        &[],
        true,
        73,
    ),
    (
        "CREATE OR REPLACE FUNCTION bs.lpad(n int, w int) RETURNS text LANGUAGE sql BEGIN ATOMIC SELECT lpad('x', 2); SELECT lpad('y', 3) || (SELECT lpad(n, 20)); END",
        "lpad",
        1,
        &[],
        true,
        141,
    ),
    (
        "CREATE PROCEDURE lpad(n int, w int) LANGUAGE sql BEGIN ATOMIC SELECT lpad('x', 2); SELECT lpad(n, 20); END",
        "lpad",
        1,
        &[],
        true,
        91,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length('x');; SELECT length(n); END",
        "length",
        1,
        &[],
        true,
        92,
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT CASE WHEN n > 0 THEN length('x') END; SELECT length(n); END",
        "length",
        1,
        &[],
        true,
        116,
    ),
    (
        "CREATE FUNCTION f(n int, m int) RETURNS int LANGUAGE sql RETURN (SELECT length(n) + length(m) FROM t LIMIT 1)",
        "length",
        0,
        &["n"],
        true,
        85,
    ),
];

#[test]
fn a_body_call_is_read_in_the_statement_refused() {
    for (sql, word, statement, hidden, qualified, p) in IN_BODY {
        let e = in_body(word, 0, *statement, hidden, *qualified, of_word(word));
        assert_eq!(raw_error_position(&e, sql), Some(*p), "{sql}");
    }
    assert_eq!(IN_BODY.len(), 28);
}

#[test]
fn an_unread_body_call_is_counted_in_its_statement_or_left_alone() {
    let earlier_statement = "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length('x'); SELECT length(n); END";
    let qualified_argument =
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN length('x') + length(f.n)";
    let subquery_column = "CREATE FUNCTION g(n int) RETURNS bool LANGUAGE sql RETURN p(true) AND (SELECT p(a) FROM t LIMIT 1)";
    let column = "CREATE FUNCTION g() RETURNS bool LANGUAGE sql BEGIN ATOMIC SELECT p(true) AND p(a) FROM t; END";
    let column_later = "CREATE FUNCTION g() RETURNS bool LANGUAGE sql BEGIN ATOMIC SELECT p(true); SELECT p(false) AND p(a) FROM t; END";
    let outer_first = "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN length(n) + (SELECT length(n) FROM t LIMIT 1)";
    let outer_last = "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN (SELECT length(n) FROM t LIMIT 1) + length(n)";
    let unsupported = EngineError::Unsupported(String::new());
    for (sql, e, p) in [
        (
            subquery_column,
            in_body("p", 0, 0, &[], true, of_word("p")),
            None,
        ),
        (
            qualified_argument,
            in_body("length", 0, 0, &[], false, of_word("length")),
            None,
        ),
        (
            earlier_statement,
            in_body("length", 0, 7, &[], true, of_word("length")),
            None,
        ),
        (
            column_later,
            in_body("p", 1, 1, &[], true, of_word("p")),
            Some(96),
        ),
        (
            column,
            in_body("p", 1, 0, &[], true, of_word("p")),
            Some(79),
        ),
        (
            earlier_statement,
            in_body("length", 0, 1, &[], true, unsupported),
            None,
        ),
        // hidden, neither of two calls spelt alike is read
        (
            outer_first,
            in_body("length", 0, 0, &["n"], true, of_word("length")),
            None,
        ),
        (
            outer_last,
            in_body("length", 1, 0, &["n"], true, of_word("length")),
            Some(94),
        ),
        (
            outer_last,
            in_body("length", 1, 0, &[], true, of_word("length")),
            Some(66),
        ),
    ] {
        assert_eq!(raw_error_position(&e, sql), p, "{sql}");
    }
}
