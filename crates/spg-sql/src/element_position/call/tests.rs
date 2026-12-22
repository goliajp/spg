use super::super::{Element, element_position};
use super::{body_call_position, call_position};
use crate::ast::Expr;
use crate::lexer::Dialect;

fn judged(e: &Expr) -> bool {
    alloc::string::ToString::to_string(e) == "length(7)"
}

fn at(sql: &str) -> Option<usize> {
    call_position(sql, Dialect::PG, "length", &judged)
}

// PostgreSQL 18.6's positions of `length(7)`, refused as `length(integer)`
const CASES: &[(&str, usize)] = &[
    ("WITH q AS (SELECT length('x')) SELECT length(7)", 39),
    (
        "WITH q AS (SELECT length('x') AS n) SELECT length(7) FROM ej",
        44,
    ),
    (
        "WITH q AS (SELECT length('x')), r AS (SELECT length('yy')) SELECT length(7)",
        67,
    ),
    (
        "WITH q AS (WITH i AS (SELECT length('x')) SELECT * FROM i) SELECT length(7)",
        67,
    ),
    (
        "WITH q AS (WITH i AS (SELECT length('x')) SELECT length(7) FROM i) SELECT 1",
        50,
    ),
    (
        "WITH RECURSIVE r(n) AS (SELECT length('x') UNION ALL SELECT n + 1 FROM r WHERE n < 3) SELECT length(7) FROM r",
        94,
    ),
    (
        "WITH RECURSIVE r(n) AS (SELECT length('x') UNION ALL SELECT length(7) FROM r WHERE n < 3) SELECT n FROM r",
        61,
    ),
    (
        "WITH q AS (SELECT length('x')), r AS (SELECT length(7)) SELECT 1",
        46,
    ),
    (
        "PREPARE p1 AS WITH q AS (SELECT length('x')) SELECT length(7)",
        53,
    ),
    ("WITH q AS (SELECT LENGTH('x')) SELECT Length(7)", 39),
    ("WITH length AS (SELECT 1) SELECT length(7)", 34),
    ("SELECT length('x') AS length, length(7)", 31),
    ("WITH length(a) AS (SELECT 1) SELECT length(7)", 37),
    (
        "WITH q AS (SELECT length('x')) UPDATE vt SET w = length(7)",
        50,
    ),
    (
        "WITH q AS (SELECT length('x')) UPDATE vt SET w = 'k' WHERE length(7) > 0",
        60,
    ),
    (
        "UPDATE vt SET a = length('x') WHERE a > 0 RETURNING length(7)",
        53,
    ),
    (
        "WITH q AS (SELECT length('x')), u AS (UPDATE vt SET w = length(7) RETURNING a) SELECT 1",
        57,
    ),
    (
        "WITH q AS (SELECT length('x') AS n) UPDATE vt SET w = 'k' FROM q WHERE length(7) > 0",
        72,
    ),
    (
        "WITH q AS (SELECT length('x')) UPDATE vt SET w = 'k' RETURNING length(7)",
        64,
    ),
    (
        "WITH q AS (SELECT length('x')) DELETE FROM vt WHERE length(7) > 0",
        53,
    ),
    (
        "DELETE FROM vt WHERE length('x') > 0 RETURNING length(7)",
        48,
    ),
    (
        "WITH q AS (SELECT length('x')), d AS (DELETE FROM vt WHERE length(7) > 0 RETURNING a) SELECT 1",
        60,
    ),
    (
        "WITH q AS (SELECT length('x')), w AS (INSERT INTO ej VALUES (length(7)) RETURNING a) SELECT 1",
        62,
    ),
    (
        "WITH q AS (SELECT length('x')), w AS (INSERT INTO ej SELECT length(7) RETURNING a) SELECT 1",
        61,
    ),
    (
        "WITH q AS (SELECT length('x')) INSERT INTO ej VALUES (length(7))",
        55,
    ),
    (
        "WITH q AS (SELECT length('x')), w AS (WITH z AS (SELECT length('yy')) INSERT INTO ej VALUES (length(7)) RETURNING a) SELECT 1",
        94,
    ),
    (
        "WITH q AS (SELECT length('x')) INSERT INTO ej SELECT length(7)",
        54,
    ),
    (
        "INSERT INTO ej VALUES (length('x')) RETURNING length(7)",
        47,
    ),
    (
        "WITH q AS (SELECT length('x')), w AS (INSERT INTO ej VALUES (length(7))) SELECT 1",
        62,
    ),
    (
        "WITH q AS (SELECT length('x')), m AS (MERGE INTO vt USING (SELECT 1 AS a) s ON vt.a = s.a WHEN MATCHED THEN UPDATE SET w = length(7)) SELECT 1",
        124,
    ),
    (
        "WITH m AS (MERGE INTO vt USING (SELECT length('ab') AS a) s ON vt.a = length(7) WHEN MATCHED THEN DELETE RETURNING vt.a) SELECT 1",
        71,
    ),
    (
        "WITH q AS (SELECT length('x')) MERGE INTO vt USING (SELECT 1 AS a) s ON vt.a = s.a WHEN MATCHED THEN UPDATE SET w = length(7)",
        117,
    ),
    (
        "WITH q AS (SELECT length('x')), m AS (MERGE INTO vt USING (SELECT 1 AS a) s ON vt.a = s.a WHEN NOT MATCHED THEN INSERT VALUES (length(7), 'k') RETURNING vt.a) SELECT 1",
        128,
    ),
    (
        "WITH q AS (SELECT length('x')), m AS (MERGE INTO vt USING (SELECT 1 AS a) s ON vt.a = length(7) WHEN MATCHED THEN DELETE) SELECT 1",
        87,
    ),
    ("SELECT length('x'), (SELECT length(7))", 29),
    ("SELECT (SELECT length('x')), length(7)", 30),
    (
        "SELECT 1 FROM ej JOIN vt ON length('x') > 0 WHERE length(7) > 0",
        51,
    ),
    (
        "SELECT n FROM (SELECT length('x') AS n) d WHERE length(7) > 0",
        49,
    ),
    (
        "SELECT length('x') FROM ej UNION ALL SELECT length(7) FROM ej",
        45,
    ),
    (
        "SELECT length('x') FROM ej GROUP BY 1 HAVING length(7) > 0 ORDER BY 1",
        46,
    ),
    (
        "SELECT 1 FROM ej WHERE EXISTS (SELECT length('x') FROM vt WHERE length(7) > 0)",
        65,
    ),
];

#[test]
fn finds_the_call_postgres_points_at() {
    for (sql, p) in CASES {
        assert_eq!(at(sql), Some(*p), "{sql}");
    }
    assert_eq!(CASES.len(), 41);
}

// the first in the text, where PostgreSQL reports the one it analyses first
const TWICE: &[(&str, usize)] = &[
    ("SELECT length(7) FROM ej JOIN vt ON length(7) > 0", 8), // PostgreSQL 37
    ("UPDATE vt SET w = length(7) WHERE length(7) > 0", 19),  // PostgreSQL 35
    ("SELECT length(7) FROM ej WHERE length(7) > 0", 8),
    ("WITH q AS (SELECT length(7)) SELECT length(7)", 19),
    ("SELECT length(7) FROM ej ORDER BY length(7)", 8),
    ("INSERT INTO ej VALUES (length(7)) RETURNING length(7)", 24),
    (
        "SELECT 1 FROM ej WHERE length(7) > 0 GROUP BY length(7)",
        24,
    ),
    ("SELECT length(7) FROM (SELECT length(7) AS n) d", 8), // PostgreSQL 31
    ("SELECT length(7) FROM ej, LATERAL (SELECT length(7)) d", 8), // PostgreSQL 43
    ("SELECT length(7) FROM generate_series(1, length(7)) g", 8), // PostgreSQL 42
    (
        "UPDATE vt SET w = length(7) FROM (SELECT length(7) AS n) d",
        19,
    ), // PostgreSQL 42
    (
        "INSERT INTO vt SELECT length(7) FROM (SELECT length(7)) d",
        23,
    ), // PostgreSQL 46
];

#[test]
fn the_first_of_two_identical_calls() {
    for (sql, p) in TWICE {
        assert_eq!(at(sql), Some(*p), "{sql}");
    }
    assert_eq!(TWICE.len(), 12);
}

#[test]
fn skips_what_is_not_the_call() {
    assert_eq!(
        call_position("SELECT length(7)", Dialect::PG, "length", &|_| false),
        None
    );
    assert_eq!(at("SELECT pg_catalog.length(7), length(7)"), Some(30));
    let call = |nth| Element::Call {
        word: "length".into(),
        nth,
    };
    let sql = "SELECT length('x'), length(7)";
    assert_eq!(element_position(sql, Dialect::PG, &call(1)), Some(21));
    assert_eq!(element_position(sql, Dialect::PG, &call(0)), None);
}

fn in_body(
    sql: &str,
    word: &str,
    statement: usize,
    judged: &dyn Fn(&Expr) -> bool,
) -> Option<usize> {
    body_call_position(sql, Dialect::PG, word, statement, judged)
}

#[test]
fn a_body_call_is_found_in_its_statement() {
    let judged = |e: &Expr| alloc::string::ToString::to_string(e) == "length(n)";
    // (statement, which statement of its body, PostgreSQL 18.6's position)
    for (sql, statement, p) in [
        (
            "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length(n) FROM t; SELECT length(n); END",
            1,
            Some(96),
        ),
        (
            "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length(n) FROM t; SELECT length(n); END",
            0,
            Some(71),
        ),
        // an empty statement is not counted
        (
            "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length('x');; SELECT length(n); END",
            1,
            Some(92),
        ),
        // a CASE's END ends no statement
        (
            "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT CASE WHEN n > 0 THEN length('x') END; SELECT length(n); END",
            1,
            Some(116),
        ),
        (
            "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN length('x') + length(n)",
            0,
            Some(72),
        ),
        (
            "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN length('x') + length(n)",
            1,
            None,
        ),
        // the body's END is no statement of it
        (
            "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length('x'); SELECT length(n); END",
            2,
            None,
        ),
        ("SELECT length(n)", 0, None),
        ("CREATE VIEW f AS SELECT length(n)", 0, None),
    ] {
        assert_eq!(in_body(sql, "length", statement, &judged), p, "{sql}");
    }
}

#[test]
fn a_body_call_is_never_outside_the_body() {
    for (sql, p) in [
        (
            "CREATE FUNCTION f(n int, w int DEFAULT length('x')) RETURNS int LANGUAGE sql RETURN length(n)",
            85,
        ),
        (
            "CREATE FUNCTION length(n int) RETURNS int LANGUAGE sql RETURN length(n)",
            63,
        ),
        (
            "CREATE FUNCTION f(return int) RETURNS int LANGUAGE sql RETURN length('x') + length(return)",
            63,
        ),
    ] {
        assert_eq!(in_body(sql, "length", 0, &|_| true), Some(p), "{sql}");
    }
    let sql = "CREATE FUNCTION lpad(n int, w int) RETURNS text LANGUAGE sql BEGIN ATOMIC SELECT lpad('x', 2); SELECT lpad('y', 3) || lpad(n, 20); END";
    for (nth, statement, p) in [(1, 1, Some(119)), (0, 1, None), (1, 5, None)] {
        let call = Element::BodyCall {
            word: "lpad".into(),
            nth,
            statement,
            hidden: alloc::vec![],
            qualified: true,
        };
        assert_eq!(element_position(sql, Dialect::PG, &call), p);
    }
}
