//! A name in a body that a column may take is not judged as the parameter
//! of that name: the function is made, as PostgreSQL 18.6 makes it. Where
//! nothing brings a column the name is the parameter, and a call no form
//! of the built-in takes is refused.

use crate::e2e_error_position_900::{query, refused};
use crate::e2e_table_locks_920::ok;

use super::body_calls::made;

const CASES: &[&str] = &[
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN (SELECT length(n) FROM t LIMIT 1)",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN (SELECT 1 WHERE EXISTS (SELECT 1 FROM t WHERE length(n) > 0))",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN (SELECT 1 WHERE 1 IN (SELECT length(n) FROM t))",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC WITH q AS (SELECT length(n) AS l FROM t) SELECT l FROM q; END",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT l FROM (SELECT length(n) AS l FROM t) q; END",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT q.l FROM t, LATERAL (SELECT length(n) AS l) q; END",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length(n) FROM u JOIN t ON true; END",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1 UNION ALL SELECT length(n) FROM t; END",
    "CREATE FUNCTION f(n int) RETURNS void LANGUAGE sql BEGIN ATOMIC INSERT INTO u SELECT length(n) FROM t; END",
    "CREATE FUNCTION f(n int) RETURNS void LANGUAGE sql BEGIN ATOMIC UPDATE u SET k = length(n) FROM t; END",
    "CREATE FUNCTION f(n int) RETURNS void LANGUAGE sql BEGIN ATOMIC DELETE FROM u USING t WHERE k = length(n); END",
    "CREATE FUNCTION f(n int) RETURNS void LANGUAGE sql BEGIN ATOMIC MERGE INTO u USING t ON u.k = t.a WHEN MATCHED THEN UPDATE SET k = length(n); END",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC INSERT INTO uk VALUES (1, 'x') RETURNING length(n); END",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length(n) FROM w AS x(n); END",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length(n) FROM (SELECT 'a'::text AS n) q; END",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC WITH q AS (SELECT 'a'::text AS n) SELECT length(n) FROM q; END",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC WITH u(n) AS (SELECT 'a'::text) SELECT (SELECT length(n) FROM u LIMIT 1); END",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT (SELECT length(n) FROM u LIMIT 1) FROM t; END",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length(n) FROM unnest(ARRAY['a']) AS n; END",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length(n) FROM (VALUES ('a')) v(n); END",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT length(n) FROM vw; END",
    "CREATE FUNCTION f(n int) RETURNS void LANGUAGE sql BEGIN ATOMIC UPDATE u SET k = (SELECT length(n) FROM t LIMIT 1); END",
    "CREATE FUNCTION f(n int) RETURNS void LANGUAGE sql BEGIN ATOMIC DELETE FROM u WHERE k IN (SELECT length(n) FROM t); END",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN (SELECT (SELECT length(n) FROM u LIMIT 1) FROM t LIMIT 1)",
    "CREATE FUNCTION f(n int) RETURNS void LANGUAGE sql BEGIN ATOMIC UPDATE uk SET k = length(n); END",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql AS $$ SELECT (SELECT length(n) FROM t LIMIT 1) $$",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql AS $$ SELECT 1 WHERE EXISTS (SELECT 1 FROM t WHERE length(n) > 0) $$",
    "CREATE FUNCTION f(n int) RETURNS bigint LANGUAGE sql AS $$ WITH q AS (SELECT length(n) AS l FROM t) SELECT count(*) FROM q $$",
    "CREATE FUNCTION f(n int) RETURNS bigint LANGUAGE sql AS $$ SELECT count(*) FROM (SELECT length(n) AS l FROM t) q $$",
    "CREATE FUNCTION f(n int) RETURNS void LANGUAGE sql AS $$ UPDATE u SET k = (SELECT length(n) FROM t LIMIT 1) $$",
    "CREATE FUNCTION f1(n int) RETURNS void LANGUAGE sql BEGIN ATOMIC DELETE FROM vw2 WHERE length(n) > 0; END",
    "CREATE FUNCTION f2(n int) RETURNS void LANGUAGE sql BEGIN ATOMIC UPDATE vw2 SET a = length(n); END",
    "CREATE FUNCTION f3(n int) RETURNS void LANGUAGE sql BEGIN ATOMIC INSERT INTO vw2 VALUES ('x', 1) RETURNING length(n); END",
    "CREATE FUNCTION f4(xmin int) RETURNS text LANGUAGE sql RETURN (SELECT age(xmin)::text FROM t LIMIT 1)",
    "CREATE FUNCTION f5(xmin int) RETURNS text LANGUAGE sql BEGIN ATOMIC SELECT age(xmin)::text FROM t; END",
    "CREATE FUNCTION f6(OUT o int, a text) LANGUAGE sql RETURN length($1)",
    "CREATE FUNCTION f7(OUT o int, a text) LANGUAGE sql AS $$ SELECT length($1) $$",
    "CREATE FUNCTION f(xmin int) RETURNS void LANGUAGE sql BEGIN ATOMIC DELETE FROM t WHERE age(xmin) IS NOT NULL; END",
    "CREATE FUNCTION f(n int) RETURNS void LANGUAGE sql AS $$ DELETE FROM vw2 WHERE length(n) > 0 $$",
    "CREATE FUNCTION f(OUT o int, a text) LANGUAGE sql BEGIN ATOMIC SELECT length($1); END",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC WITH q AS (SELECT length(n) AS l FROM t) SELECT 1; END",
    "CREATE FUNCTION f(\"N\" int, n text) RETURNS int LANGUAGE sql RETURN length(n)",
    "CREATE FUNCTION f(INOUT o int, a text) LANGUAGE sql RETURN length($2)",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN (SELECT length(f.n) FROM t AS f LIMIT 1)",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1 UNION ALL SELECT length(n) FROM t; END",
    "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT (SELECT length(n)) FROM vw; END",
];

#[test]
fn a_reference_a_column_may_take_is_not_judged() {
    let (_guard, mut s) = made();
    for sql in [
        "CREATE TABLE uk (k int PRIMARY KEY, n text)",
        "CREATE TABLE tb (n bool)",
        "CREATE TABLE w (z text)",
        "CREATE VIEW vw AS SELECT 'a'::text AS n",
        "CREATE VIEW vw2 AS SELECT n, a FROM t",
    ] {
        ok(&mut s, sql);
    }
    for sql in CASES {
        ok(&mut s, "BEGIN");
        let answer: Vec<(char, String)> = (query(&mut s, sql).iter())
            .filter(|m| matches!(m.ty, b'C' | b'E'))
            .map(|m| (m.ty as char, String::from_utf8_lossy(&m.body).into_owned()))
            .collect();
        let made = [('C', "CREATE FUNCTION\0".to_string())];
        assert_eq!(answer, made, "{sql}");
        ok(&mut s, "ROLLBACK");
    }
    assert_eq!(CASES.len(), 46);
}

// (statement, the position)
const REFUSED: &[(&str, Option<&str>)] = &[
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN (SELECT length(n))",
        Some("66"),
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN (SELECT length(n) FROM t LIMIT 1) + length(n)",
        Some("94"),
    ),
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN (SELECT length(n) ORDER BY length(n))",
        Some("66"),
    ),
    // PostgreSQL answers 58; the same words later are a column's
    (
        "CREATE FUNCTION f(n int) RETURNS int LANGUAGE sql RETURN length(n) + (SELECT length(n) FROM t LIMIT 1)",
        None,
    ),
];

#[test]
fn a_parameter_where_nothing_brings_a_column_is_still_refused() {
    let (_guard, mut s) = made();
    let gone = "function length(integer) does not exist";
    for (sql, p) in REFUSED {
        let (code, message, got) = refused(&mut s, sql);
        assert_eq!((code.as_str(), message.as_str()), ("42883", gone), "{sql}");
        assert_eq!(got.as_deref(), *p, "{sql}");
    }
    assert_eq!(REFUSED.len(), 4);
}
