//! 9.2.0 — a value whose type is settled before the statement runs is
//! written to a column by PostgreSQL's assignment rule: the same type, an
//! implicit or assignment cast, or anything into a string type; any other
//! type is refused with 42804. SPG converted every value as if it had been
//! cast explicitly, so text went into integer, date, jsonb, boolean and
//! uuid columns and an integer into a boolean, while an integer into a
//! text column and a fraction into an integer column through
//! `INSERT … SELECT` were refused. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

pub(crate) fn refused(col: &str, to: &str, from: &str) -> String {
    format!("42804 column \"{col}\" is of type {to} but expression is of type {from}")
}

#[test]
fn a_typed_value_must_fit_its_column() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE ce (i int, b bigint, n numeric, d date, ts timestamptz, j jsonb, \
         bo boolean, t text, v varchar(5), r regrole, u uuid, a int[])",
    );
    for (sql, col, to, from) in [
        (
            "INSERT INTO ce (i) SELECT '1'::text",
            "i",
            "integer",
            "text",
        ),
        (
            "INSERT INTO ce (i) VALUES ('1'::text)",
            "i",
            "integer",
            "text",
        ),
        (
            "INSERT INTO ce (b) VALUES ('2'::varchar)",
            "b",
            "bigint",
            "character varying",
        ),
        (
            "INSERT INTO ce (n) SELECT '1.5'::text",
            "n",
            "numeric",
            "text",
        ),
        (
            "INSERT INTO ce (d) SELECT '2026-01-01'::text",
            "d",
            "date",
            "text",
        ),
        (
            "INSERT INTO ce (ts) SELECT now()::text",
            "ts",
            "timestamp with time zone",
            "text",
        ),
        ("INSERT INTO ce (j) SELECT '{}'::text", "j", "jsonb", "text"),
        (
            "INSERT INTO ce (bo) SELECT 'true'::text",
            "bo",
            "boolean",
            "text",
        ),
        (
            "INSERT INTO ce (r) SELECT 'bench'::text",
            "r",
            "regrole",
            "text",
        ),
        (
            "INSERT INTO ce (u) SELECT '00000000-0000-0000-0000-000000000001'::text",
            "u",
            "uuid",
            "text",
        ),
        (
            "INSERT INTO ce (a) SELECT '{1,2}'::text",
            "a",
            "integer[]",
            "text",
        ),
        ("INSERT INTO ce (bo) SELECT 1", "bo", "boolean", "integer"),
        ("INSERT INTO ce (i) SELECT true", "i", "integer", "boolean"),
        (
            "INSERT INTO ce (a) VALUES (ARRAY['1', '2'])",
            "a",
            "integer[]",
            "text[]",
        ),
        (
            "INSERT INTO ce (a) VALUES (ARRAY[true])",
            "a",
            "integer[]",
            "boolean[]",
        ),
        (
            "INSERT INTO ce (i) SELECT '1' UNION SELECT '2'",
            "i",
            "integer",
            "text",
        ),
        (
            "INSERT INTO ce (i) SELECT t FROM ce WHERE false",
            "i",
            "integer",
            "text",
        ),
        ("UPDATE ce SET i = '5'::text", "i", "integer", "text"),
        (
            "UPDATE ce SET i = NULL::text WHERE false",
            "i",
            "integer",
            "text",
        ),
        (
            "UPDATE ce SET i = upper('a') WHERE false",
            "i",
            "integer",
            "text",
        ),
        (
            "UPDATE ce SET (i, t) = ('1'::text, 'x')",
            "i",
            "integer",
            "text",
        ),
        ("UPDATE ce SET bo = 1", "bo", "boolean", "integer"),
        (
            "PREPARE p1(text) AS INSERT INTO ce (i) VALUES ($1)",
            "i",
            "integer",
            "text",
        ),
    ] {
        assert_eq!(err(&mut s, sql), refused(col, to, from), "{sql}");
    }
    let msgs = query(&mut s, "INSERT INTO ce (i) VALUES ('1'::text)");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("an error");
    assert_eq!(
        field(&e.body, b'H').as_deref(),
        Some("You will need to rewrite or cast the expression.")
    );
    // an untyped literal is the column's to read, and an empty table
    // still has its statement judged
    ok(
        &mut s,
        "INSERT INTO ce (i, d, j, bo) VALUES ('1', '2026-01-01', '{}', 'true')",
    );
    assert_eq!(one(&mut s, "SELECT count(*) FROM ce"), "1");
    let _ = child.kill();
}

#[test]
fn every_statement_that_writes_a_column_is_judged() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE ce (i int PRIMARY KEY, t text, n numeric, bo boolean)",
    );
    ok(&mut s, "INSERT INTO ce VALUES (1, 'a', 1, true)");
    for sql in [
        "INSERT INTO ce VALUES (2, 'b'::text, 2, false), ('3'::text, 'c', 3, true)",
        "INSERT INTO ce VALUES (1, 'd', 4, true) ON CONFLICT (i) DO UPDATE SET i = 'x'::text",
        "INSERT INTO ce VALUES (1, 'd', 4, true) ON CONFLICT (i) DO UPDATE SET i = EXCLUDED.t",
        "MERGE INTO ce USING (SELECT 1 AS k) s ON ce.i = s.k \
         WHEN MATCHED THEN UPDATE SET i = 'y'::text",
        "MERGE INTO ce USING (SELECT 9 AS k) s ON ce.i = s.k \
         WHEN NOT MATCHED THEN INSERT (i) VALUES ('9'::text)",
    ] {
        assert_eq!(err(&mut s, sql), refused("i", "integer", "text"), "{sql}");
    }
    assert_eq!(one(&mut s, "SELECT string_agg(i::text, ',') FROM ce"), "1");
    // what PostgreSQL accepts goes on being accepted
    ok(
        &mut s,
        "INSERT INTO ce (i, t) SELECT 10, t FROM ce WHERE false",
    );
    ok(&mut s, "UPDATE ce SET t = 5 WHERE false");
    ok(&mut s, "UPDATE ce SET n = 1.5::float8 WHERE false");
    ok(&mut s, "UPDATE ce SET i = i + 0.5 WHERE false");
    ok(&mut s, "PREPARE p2 AS INSERT INTO ce (i) VALUES ($1)");
    ok(&mut s, "EXECUTE p2('77')");
    assert_eq!(
        one(&mut s, "SELECT string_agg(i::text, ',' ORDER BY i) FROM ce"),
        "1,77"
    );
    let _ = child.kill();
}

#[test]
fn an_assignment_converts_as_postgresql_does() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE cv (i int, b bigint, t text, v varchar(3), c char(4), ta text[], ia int[])",
    );
    for sql in [
        "INSERT INTO cv (i) SELECT 1.7",
        "INSERT INTO cv (b) SELECT 2.5::numeric",
        "INSERT INTO cv (i) SELECT 1.5::float8",
        "INSERT INTO cv (i) SELECT s FROM (SELECT 2.5 AS s) q",
        "INSERT INTO cv (t) SELECT 1",
        "INSERT INTO cv (t) VALUES (true), (1.50)",
        "INSERT INTO cv (v) SELECT 12::int",
        "INSERT INTO cv (c) SELECT 1",
        "INSERT INTO cv (ta) VALUES (ARRAY[1, 2])",
        "INSERT INTO cv (ia) SELECT ARRAY[1.5]",
        "INSERT INTO cv (ia) VALUES (ARRAY[]::int[])",
        "INSERT INTO cv (ia) VALUES ('{NULL}')",
        "INSERT INTO cv (ia) SELECT ia FROM cv WHERE ia = '{NULL}'",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(&mut s, "INSERT INTO cv (v) VALUES (12345)"),
        "22001 value too long for type character varying(3)"
    );
    for (sql, want) in [
        (
            "SELECT string_agg(i::text, ',' ORDER BY i) FROM cv",
            "2,2,3",
        ),
        ("SELECT b FROM cv WHERE b IS NOT NULL", "3"),
        (
            "SELECT string_agg(t, ',' ORDER BY t) FROM cv",
            "1,1.50,true",
        ),
        ("SELECT v FROM cv WHERE v IS NOT NULL", "12"),
        ("SELECT '[' || c || ']' FROM cv WHERE c IS NOT NULL", "[1]"),
        ("SELECT ta FROM cv WHERE ta IS NOT NULL", "{1,2}"),
        (
            "SELECT string_agg(ia::text, ',' ORDER BY ia) FROM cv",
            "{},{2},{NULL},{NULL}",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "UPDATE cv SET i = 5.5 WHERE i = 3");
    assert_eq!(one(&mut s, "SELECT max(i) FROM cv"), "6");
    let _ = child.kill();
}

#[test]
fn a_column_is_typed_by_the_relation_it_names() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE ce (i int, t text)",
        "CREATE TABLE x (c text)",
        "CREATE TABLE y (c int)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(&mut s, "INSERT INTO ce (i) SELECT t FROM ce a1, ce a2"),
        "42702 column reference \"t\" is ambiguous"
    );
    assert_eq!(
        err(&mut s, "INSERT INTO ce (i) SELECT x.c FROM x, y"),
        refused("i", "integer", "text")
    );
    for sql in [
        "INSERT INTO ce (i) SELECT y.c FROM x, y",
        "INSERT INTO ce (i) WITH ce AS (SELECT 1 AS t) SELECT t FROM ce",
        "INSERT INTO ce (i) SELECT t FROM (SELECT 1 AS t) ce",
        "INSERT INTO ce (t) SELECT 1.5::float8",
        "INSERT INTO ce (i) SELECT 2.5::float8",
        "INSERT INTO ce (i) SELECT 3.5::real",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(coalesce(i::text, t), ',' ORDER BY i) FROM ce"
        ),
        "1,1,2,4,1.5"
    );
    let _ = child.kill();
}

/// A function or a join in FROM leaves a column's type to the rows: an
/// aggregate over one is not refused for the type it would have had over
/// text, while a type that holds whatever the columns are still is.
#[test]
fn a_type_read_from_a_function_or_a_join_is_left_to_the_rows() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE ag (i int[], n int)",
        "CREATE TABLE aj1 (k int, x int)",
        "CREATE TABLE aj2 (k int)",
        "INSERT INTO aj1 VALUES (1, 10), (2, 20)",
        "INSERT INTO aj2 VALUES (1), (2)",
        "INSERT INTO ag (i) SELECT array_agg(g) FROM generate_series(1, 3) g",
        "INSERT INTO ag (i) SELECT array_agg(aj1.x) FROM aj1 JOIN aj2 ON aj1.k = aj2.k",
    ] {
        ok(&mut s, sql);
    }
    for sql in [
        "INSERT INTO ag (n) SELECT g::text FROM generate_series(1, 2) g",
        "INSERT INTO ag (n) SELECT upper(g::text) FROM generate_series(1, 2) g",
    ] {
        assert_eq!(err(&mut s, sql), refused("n", "integer", "text"), "{sql}");
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(i::text, ' ' ORDER BY cardinality(i)) FROM ag"
        ),
        "{10,20} {1,2,3}"
    );
    let _ = child.kill();
}
