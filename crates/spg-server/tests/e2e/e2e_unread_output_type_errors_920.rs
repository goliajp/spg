//! 9.2.0 — a query inside another one is analysed in full, as PostgreSQL
//! 18.6 analyses it, though nothing reads what it computes.
//!
//! An output nothing reads was dropped before its types were looked at, so
//! `SELECT count(*) FROM (SELECT a + 'x' b FROM mt) s` counted the rows.
//! What only fails on a row (`1/0`) is still dropped. Expected values are
//! PostgreSQL 18.6's.
//!
//! A parameter, a variable or an outer row's value substituted in is not a
//! constant written in the query: a NULL of a declared type is not an
//! untyped NULL, and a declared parameter type holds in a nested query
//! too. A log an older build wrote replays what that build committed.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

mod folded;
mod set_types;
mod substituted;

fn tables(s: &mut std::net::TcpStream) {
    ok(s, "CREATE TABLE mt (a int, t text, d date, bo bool)");
    ok(
        s,
        "INSERT INTO mt VALUES (1, '1', '2020-01-01', true), (2, '2', '2020-01-02', false)",
    );
    ok(s, "CREATE TABLE em (a int, t text, d date, bo bool)");
}

/// `sql` is refused with `code` and `message`.
fn refused(s: &mut std::net::TcpStream, sql: &str, code: &str, message: &str) {
    let msgs = query(s, sql);
    let Some(e) = msgs.iter().find(|m| m.ty == b'E') else {
        panic!("{sql}: not refused");
    };
    assert_eq!(field(&e.body, b'M').as_deref(), Some(message), "{sql}");
    assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
}

const INT: &str = "invalid input syntax for type integer: \"x\"";
const BOOL: &str = "invalid input syntax for type boolean: \"zz\"";

#[test]
fn a_constant_its_type_cannot_read_is_refused_wherever_it_stands() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    tables(&mut s);
    for sql in [
        "SELECT count(*) FROM (SELECT a + 'x' b FROM mt) s",
        "SELECT count(*) FROM (SELECT a + 'x' b FROM em) s",
        "SELECT a FROM (SELECT a, a + 'x' b FROM mt) s",
        "SELECT a, count(*) FROM (SELECT a, a + 'x' b FROM mt) s GROUP BY a",
        "SELECT count(*) FROM (SELECT 'x' - a b FROM em) s",
        "SELECT count(*) FROM (SELECT a = 'x' b FROM em) s",
        "SELECT count(*) FROM (SELECT 'x'::int b FROM em) s",
        "SELECT count(*) FROM (SELECT a + 'x' IS NULL b FROM em) s",
        "SELECT count(*) FROM mt, LATERAL (SELECT mt.a + 'x' y) l",
        "SELECT count(*) FROM (SELECT a b FROM em UNION ALL SELECT a + 'x' FROM em) s",
        "SELECT count(*) FROM (SELECT q.a FROM (SELECT a, a + 'x' b FROM em) q) s",
        "SELECT count(*) FROM (SELECT q.a + 'x' b FROM (SELECT a FROM em) q) s",
        "SELECT count(*) FROM (SELECT (SELECT a + 'x') b FROM em) s",
        "WITH c AS (SELECT a + 'x' b FROM em) SELECT 1",
        "WITH c AS MATERIALIZED (SELECT a + 'x' b FROM em) SELECT 1",
        "WITH c AS (SELECT a FROM em) SELECT count(*) FROM (SELECT a + 'x' b FROM c) s",
        "SELECT EXISTS (SELECT a + 'x' FROM em)",
        "SELECT EXISTS (SELECT 1 FROM em ORDER BY a + 'x')",
        "SELECT EXISTS (SELECT 1 FROM em GROUP BY a + 'x')",
        "SELECT EXISTS (SELECT DISTINCT ON (a + 'x') 1 FROM em)",
        "SELECT count(*) FROM mt WHERE EXISTS (SELECT em.a + 'x' FROM em WHERE em.a = mt.a)",
        "SELECT 1 FROM mt WHERE a IN (SELECT a FROM (SELECT a, a + 'x' b FROM em) s)",
        "CREATE VIEW v1 AS SELECT count(*) FROM (SELECT a + 'x' b FROM em) s",
        "CREATE TABLE ct AS SELECT a FROM (SELECT a, a + 'x' b FROM em) s",
        "INSERT INTO em (a) SELECT a FROM (SELECT a, a + 'x' b FROM em) s",
        "UPDATE em SET a = s.a FROM (SELECT a, a + 'x' b FROM em) s",
        "DELETE FROM em USING (SELECT a, a + 'x' b FROM em) s WHERE em.a = s.a",
        "EXPLAIN SELECT count(*) FROM (SELECT a + 'x' b FROM em) s",
        "PREPARE p AS SELECT count(*) FROM (SELECT a + 'x' b FROM em) s",
    ] {
        refused(&mut s, sql, "22P02", INT);
    }
    ok(&mut s, "CREATE TYPE mood AS ENUM ('sad')");
    ok(&mut s, "CREATE TABLE me (m mood, ms mood[])");
    ok(
        &mut s,
        "SELECT count(*) FROM (SELECT ms = '{sad}' b FROM me) s",
    );
    for (sql, code, message) in [
        (
            "SELECT count(*) FROM (SELECT a FROM em UNION ALL SELECT 'x' FROM em) s",
            "22P02",
            INT,
        ),
        (
            "SELECT count(*) FROM (SELECT a FROM em UNION ALL SELECT d FROM em) s",
            "42804",
            "UNION types integer and date cannot be matched",
        ),
        (
            "SELECT count(*) FROM (SELECT m = 'zz' b FROM me) s",
            "22P02",
            "invalid input value for enum mood: \"zz\"",
        ),
        (
            "SELECT count(*) FROM (SELECT d BETWEEN 'x' AND 'y' b FROM em) s",
            "22007",
            "invalid input syntax for type date: \"x\"",
        ),
    ] {
        refused(&mut s, sql, code, message);
    }
    let sql = "SELECT count(*) FROM (SELECT a + 'x' b FROM mt) s";
    let msgs = query(&mut s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
    let at = sql.find("'x'").expect("literal") + 1;
    assert_eq!(field(&e.body, b'P'), Some(at.to_string()));
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_construct_reads_its_constants_before_any_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    tables(&mut s);
    for (e, code, message) in [
        ("CASE WHEN a = 1 THEN 1 ELSE 'x' END", "22P02", INT),
        ("CASE a WHEN 'x' THEN 1 END", "22P02", INT),
        ("CASE WHEN 'zz' THEN 1 END", "22P02", BOOL),
        ("bo AND 'zz'", "22P02", BOOL),
        ("ARRAY[1, 'x']", "22P02", INT),
        ("a IN (1, 'x')", "22P02", INT),
        ("coalesce(a, 'x')", "22P02", INT),
        (
            "bo OR a",
            "42804",
            "argument of OR must be type boolean, not type integer",
        ),
        (
            "NOT a",
            "42804",
            "argument of NOT must be type boolean, not type integer",
        ),
        (
            "CASE WHEN a THEN 1 END",
            "42804",
            "argument of CASE/WHEN must be type boolean, not type integer",
        ),
        (
            "CASE WHEN bo THEN a ELSE d END",
            "42804",
            "CASE types date and integer cannot be matched",
        ),
        ("a::date", "42846", "cannot cast type integer to date"),
        ("bo::date", "42846", "cannot cast type boolean to date"),
        (
            "a + bo",
            "42883",
            "operator does not exist: integer + boolean",
        ),
    ] {
        refused(&mut s, &format!("SELECT {e} FROM em"), code, message);
        let unread = format!("SELECT count(*) FROM (SELECT {e} b FROM em) s");
        refused(&mut s, &unread, code, message);
    }
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn what_only_a_row_would_fail_is_still_not_computed() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    tables(&mut s);
    ok(&mut s, "CREATE DOMAIN posi AS int CHECK (value > 0)");
    for (e, rows) in [
        ("a + '1'", "2"),
        ("1 / 0", "2"),
        ("a / 0", "2"),
        ("t::int", "2"),
        ("'x'::text::int", "2"),
        ("99999::smallint", "2"),
        ("d - '2020-01-01'", "2"),
        ("a || 'x'", "2"),
        ("'-1'::posi", "2"),
        ("a + d", "2"),
        ("coalesce(t, 'x')", "2"),
        ("CASE WHEN bo THEN t ELSE 'x' END", "2"),
        ("a IN (1, '2')", "2"),
        ("bo AND 't'", "2"),
        ("a::bool", "2"),
        ("abs(a / 0)", "2"),
        ("length(a::text) / 0", "2"),
    ] {
        let sql = format!("SELECT count(*) FROM (SELECT {e} b FROM mt) s");
        assert_eq!(one(&mut s, &sql), rows, "{sql}");
    }
    for sql in [
        "SELECT count(*) FROM mt, LATERAL (SELECT abs(mt.a / 0) y) l",
        "SELECT count(*) FROM (SELECT a / 0 y FROM mt) s, LATERAL (SELECT s.y) z",
        "SELECT count(*) FROM (SELECT a, b FROM (SELECT a, a / 0 b FROM mt) i) s",
        "SELECT count(*) FROM (SELECT a / 0 y FROM mt) s, LATERAL (SELECT s.y) z, \
         LATERAL (SELECT z.y + 1 q) w",
    ] {
        assert_eq!(one(&mut s, sql), "2", "{sql}");
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM (SELECT sum(a), 1 + 1 FROM mt) s"
        ),
        "1"
    );
    assert_eq!(one(&mut s, "SELECT EXISTS (SELECT 1/0)"), "t");
    assert_eq!(one(&mut s, "WITH c AS (SELECT 1/0) SELECT 1"), "1");
    refused(
        &mut s,
        "SELECT count(*) FROM (SELECT 'x'::posi b FROM em) s",
        "22P02",
        INT,
    );
    ok(
        &mut s,
        "CREATE VIEW v2 AS SELECT count(*) c FROM (SELECT a + '1' b FROM mt) s",
    );
    assert_eq!(one(&mut s, "SELECT * FROM v2"), "2");
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

fn params_tables(s: &mut std::net::TcpStream) {
    ok(
        s,
        "CREATE TABLE t (id int, a int, n numeric, ia int[], ts timestamp, bo bool)",
    );
    ok(
        s,
        "INSERT INTO t VALUES (1, 1, 4, '{1}', '2020-01-01', true), \
         (2, NULL, 5, '{2}', '2020-01-02', false)",
    );
    ok(s, "CREATE TABLE k (a int, note text)");
}

#[test]
fn a_null_of_a_declared_type_takes_a_minus() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    params_tables(&mut s);
    for sql in [
        "PREPARE q1(int) AS SELECT -$1",
        "PREPARE q2(int) AS UPDATE k SET a = -$1",
        "PREPARE q3(int) AS INSERT INTO k (a) VALUES (-$1)",
        "PREPARE q4(int) AS SELECT count(*) FROM (SELECT a / 0 x, -$1 y FROM t) s",
        "CREATE FUNCTION f1(i int) RETURNS int LANGUAGE plpgsql AS \
         $$ DECLARE x int; BEGIN SELECT -i INTO x; RETURN x; END $$",
        "CREATE FUNCTION f2(i int) RETURNS bigint LANGUAGE plpgsql AS \
         $$ BEGIN RETURN (SELECT count(*) FROM t WHERE a = -i); END $$",
        "CREATE FUNCTION f3(i int) RETURNS numeric LANGUAGE plpgsql AS \
         $$ DECLARE r record; BEGIN SELECT * INTO r FROM t WHERE id = i; \
         RETURN (SELECT -r.n); END $$",
        "CREATE FUNCTION f4(i int) RETURNS SETOF int LANGUAGE sql AS $$ SELECT -$1 FROM t $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("EXECUTE q1(NULL)", "NULL"),
        ("EXECUTE q4(NULL)", "2"),
        ("SELECT f1(NULL) IS NULL", "t"),
        ("SELECT f2(NULL)", "0"),
        ("SELECT f3(NULL) IS NULL", "t"),
        ("SELECT count(*) FROM f4(NULL)", "2"),
        (
            "SELECT (SELECT -u.a FROM t u WHERE u.id = t.id) FROM t ORDER BY id",
            "-1,NULL",
        ),
        (
            "SELECT (SELECT q FROM (SELECT -t.a q) s) FROM t ORDER BY id",
            "-1,NULL",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "EXECUTE q2(NULL)");
    ok(&mut s, "EXECUTE q3(NULL)");
    assert_eq!(one(&mut s, "SELECT count(*) FROM k WHERE a IS NULL"), "1");
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_declared_parameter_type_holds_in_a_nested_query() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    params_tables(&mut s);
    for (prepare, execute, want) in [
        (
            "PREPARE z1(numeric) AS SELECT * FROM (SELECT n * -$1 q FROM t) s ORDER BY q",
            "EXECUTE z1(1)",
            "-5,-4",
        ),
        (
            "PREPARE z2(int[]) AS SELECT * FROM (SELECT ia || $1 q FROM t) s ORDER BY q",
            "EXECUTE z2('{9}')",
            "{1,9},{2,9}",
        ),
        (
            "PREPARE z3(int) AS WITH w AS (SELECT id * -$1 x FROM t) SELECT * FROM w ORDER BY x",
            "EXECUTE z3(2)",
            "-4,-2",
        ),
        (
            "PREPARE z4(interval) AS SELECT * FROM (SELECT ts + (-$1) q FROM t) s ORDER BY q",
            "EXECUTE z4('1 day')",
            "2019-12-31 00:00:00,2020-01-01 00:00:00",
        ),
        (
            "PREPARE y1(numeric) AS SELECT n * -$1 q FROM t ORDER BY q",
            "EXECUTE y1(1)",
            "-5,-4",
        ),
        (
            "PREPARE y3(int[]) AS SELECT ia || $1 q FROM t ORDER BY q",
            "EXECUTE y3('{9}')",
            "{1,9},{2,9}",
        ),
        (
            "PREPARE y2(interval) AS SELECT ts + (-$1) q FROM t ORDER BY q",
            "EXECUTE y2('1 day')",
            "2019-12-31 00:00:00,2020-01-01 00:00:00",
        ),
        (
            "PREPARE c1(int) AS SELECT count(*) FROM (SELECT coalesce(a, $1) b FROM t) s",
            "EXECUTE c1(7)",
            "2",
        ),
        (
            "PREPARE c2(bool) AS SELECT count(*) FROM (SELECT bo AND $1 b FROM t) s",
            "EXECUTE c2(true)",
            "2",
        ),
        (
            "PREPARE c3(int) AS SELECT count(*) FROM \
             (SELECT CASE WHEN bo THEN a ELSE $1 END b FROM t) s",
            "EXECUTE c3(NULL)",
            "2",
        ),
        (
            "PREPARE c4(int) AS SELECT count(*) FROM (SELECT a / 0 x, n * $1 y FROM t) s",
            "EXECUTE c4(NULL)",
            "2",
        ),
    ] {
        ok(&mut s, prepare);
        assert_eq!(one(&mut s, execute), want, "{prepare}");
    }
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_null_argument_keeps_its_type_for_the_overload() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    params_tables(&mut s);
    for sql in [
        "CREATE FUNCTION num_nulls(int, int) RETURNS text LANGUAGE sql AS $$ SELECT 'user nn' $$",
        "CREATE FUNCTION g1(i int) RETURNS text LANGUAGE plpgsql AS \
         $$ BEGIN RETURN num_nulls(i, i); END $$",
        "CREATE FUNCTION g2(i int) RETURNS text LANGUAGE sql AS $$ SELECT num_nulls(i, i)::text $$",
        "CREATE FUNCTION g3(i int) RETURNS text LANGUAGE plpgsql AS \
         $$ DECLARE r text; BEGIN SELECT num_nulls(i, i) INTO r; RETURN r; END $$",
        "PREPARE p4(int) AS SELECT num_nulls($1, $1)",
        "PREPARE p5(int) AS SELECT * FROM (SELECT num_nulls($1, $1) q FROM t) s",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT g1(NULL)", "user nn"),
        ("SELECT g2(NULL)", "user nn"),
        ("SELECT g3(NULL)", "user nn"),
        ("EXECUTE p4(NULL)", "user nn"),
        ("EXECUTE p5(NULL)", "user nn,user nn"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_correlated_subquery_calls_a_function_that_checks_its_own() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    params_tables(&mut s);
    ok(
        &mut s,
        "CREATE FUNCTION fx(i int) RETURNS bigint LANGUAGE plpgsql AS \
         $$ BEGIN RETURN (SELECT count(*) FROM (SELECT a + 'x' b FROM t) s); END $$",
    );
    for sql in [
        "SELECT (SELECT fx(t.a)) FROM t WHERE id = 1",
        "SELECT id, (SELECT fx(u.a) FROM t u WHERE u.id = t.id) FROM t",
    ] {
        let e = err(&mut s, sql);
        assert!(e.contains("22P02"), "{sql}: {e}");
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM t WHERE EXISTS \
             (SELECT 1 FROM (SELECT u.a + t.a q FROM t u WHERE u.id = t.id) s)"
        ),
        "2"
    );
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_log_an_older_build_wrote_replays_what_it_committed() {
    let dir = unique_dir();
    // a log with no numbering record first is a release before 9.2.0's,
    // which committed these: nothing read the output its types refuse, so
    // it was dropped unread
    let mut log = Vec::new();
    for sql in [
        "CREATE TABLE t (id int, a int, n numeric, ia int[], ts timestamp, bo bool)",
        "INSERT INTO t VALUES (1, 1, 4, '{1}', '2020-01-01', true), \
         (2, NULL, 5, '{2}', '2020-01-02', false)",
        "CREATE TABLE k (a int, note text)",
        "INSERT INTO k VALUES (1, 'sub'), (2, 'sub')",
        "CREATE TYPE m AS ENUM ('a')",
        "CREATE TABLE e (id int, mood m)",
        "INSERT INTO e VALUES (1, 'a')",
        "UPDATE k SET note = note || '!' WHERE EXISTS (SELECT a + 'x' FROM t)",
        "DELETE FROM k WHERE a = 2 AND EXISTS (SELECT 1 FROM (SELECT a, a + 'x' b FROM t) s)",
        "CREATE VIEW vv AS SELECT count(*) c FROM (SELECT a + 'x' b FROM t) s",
        "INSERT INTO k SELECT -NULL, 'neg' FROM t",
        // and what no row reached: a grouping key, a construct, a cast
        "INSERT INTO k SELECT 7, 'g' FROM t GROUP BY CASE WHEN a < 0 THEN a + 'x' END",
        "UPDATE k SET note = note || 'i' WHERE a = 1 OR (a < 0 AND a IN (5, 'x'))",
        "UPDATE e SET id = 2 WHERE id = 1 OR (id < 0 AND mood = 'nope')",
        "INSERT INTO k SELECT 9, 'c' FROM t WHERE id = 1 OR (id < 0 AND ts::int = 0)",
    ] {
        log.extend(crate::e2e_variadic_builtin_overload_920::auto_commit_record(sql));
    }
    std::fs::write(dir.join("d.wal"), &log).unwrap();
    let (mut child, mut s) = start(&dir);
    assert_eq!(
        one(
            &mut s,
            "SELECT coalesce(a::text, '-') || ':' || note FROM k ORDER BY a, note"
        ),
        "1:sub!i,7:g,9:c,-:neg,-:neg"
    );
    assert_eq!(one(&mut s, "SELECT id FROM e"), "2");
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_views WHERE viewname = 'vv'"
        ),
        "1"
    );
    // a statement a client sends is refused as before
    refused(
        &mut s,
        "UPDATE k SET note = note || '!' WHERE EXISTS (SELECT a + 'x' FROM t)",
        "22P02",
        INT,
    );
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}
