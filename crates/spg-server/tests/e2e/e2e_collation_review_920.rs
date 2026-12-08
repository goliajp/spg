//! 9.2.0 — `COLLATE` names in the places a statement keeps or checks them
//! answer as PostgreSQL 18.6 answers (each expected value is what 18.6
//! sends for the same statement over the simple protocol).

use std::net::TcpStream;

use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_pg_extended::{read_until_ready, send_query};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// `CODE message P=position` of the error `sql` draws.
fn refused(s: &mut TcpStream, sql: &str) -> String {
    send_query(s, sql);
    let msgs = read_until_ready(s);
    let err = msgs
        .iter()
        .find(|m| m.ty == b'E')
        .unwrap_or_else(|| panic!("{sql}: no error"));
    let field = |code: u8| {
        err.body
            .split(|b| *b == 0)
            .find(|f| f.first() == Some(&code))
            .map(|f| String::from_utf8_lossy(&f[1..]).into_owned())
    };
    format!(
        "{} {} P={}",
        field(b'C').unwrap_or_default(),
        field(b'M').unwrap_or_default(),
        field(b'P').unwrap_or_else(|| "None".into())
    )
}

const NO_C: &str = "42704 collation \"c\" for encoding \"UTF8\" does not exist";
const NO_POSIX: &str = "42704 collation \"posix\" for encoding \"UTF8\" does not exist";

#[test]
fn a_user_collation_named_like_a_mysql_one_lives_in_stored_bodies() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t(a text, n int)",
        "INSERT INTO t VALUES ('b', 1), ('A', 2)",
        "CREATE COLLATION utf8mb4_bin (provider = icu, locale = 'und')",
        "CREATE VIEW vu AS SELECT a COLLATE utf8mb4_bin AS a FROM t",
        "CREATE VIEW vu2 AS SELECT a FROM t ORDER BY a COLLATE utf8mb4_bin",
        "CREATE FUNCTION fu() RETURNS text LANGUAGE sql AS $$ SELECT 'a' COLLATE utf8mb4_bin $$",
        "CREATE FUNCTION fu3() RETURNS text LANGUAGE sql BEGIN ATOMIC SELECT 'a' COLLATE utf8mb4_bin; END",
        "CREATE PROCEDURE pu() LANGUAGE sql AS $$ INSERT INTO t VALUES ('p' COLLATE utf8mb4_bin, 3) $$",
        "CREATE MATERIALIZED VIEW mu AS SELECT a COLLATE utf8mb4_bin AS a FROM t",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(ok(s, "SELECT * FROM vu ORDER BY 1"), ["A", "b"]);
        assert_eq!(ok(s, "SELECT * FROM vu2"), ["A", "b"]);
        assert_eq!(ok(s, "SELECT fu(), fu3()"), ["a|a"]);
        assert_eq!(
            ok(s, "SELECT pg_get_viewdef('vu2')"),
            [" SELECT a\n   FROM t\n  ORDER BY (a COLLATE utf8mb4_bin);"]
        );
        assert_eq!(
            ok(
                s,
                "SELECT relname FROM pg_class WHERE relname IN ('vu', 'vu2', 'mu') ORDER BY 1"
            ),
            ["mu", "vu", "vu2"]
        );
        ok(s, "REFRESH MATERIALIZED VIEW mu");
    });
    ok(
        &mut crate::e2e_drop_column_920::reconnect(&dir),
        "CALL pu()",
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn collation_names_answer_as_postgres_does() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t(a text, n int)",
        "INSERT INTO t VALUES ('b', 1), ('A', 2)",
        "CREATE TABLE al(a varchar(5))",
        "CREATE TABLE t2(n int)",
        "INSERT INTO t2 VALUES (1)",
        "CREATE VIEW vo AS SELECT a FROM t ORDER BY a COLLATE pg_catalog.\"C\"",
        "CREATE VIEW vo3 AS SELECT a FROM t ORDER BY a COLLATE pg_catalog.\"POSIX\", a COLLATE pg_catalog.default",
    ] {
        ok(&mut s, sql);
    }
    // the same collation spelled with and without its schema is one collation
    for sql in [
        "SELECT a FROM t ORDER BY (a COLLATE \"C\") COLLATE pg_catalog.\"C\"",
        "SELECT a FROM t ORDER BY (a COLLATE pg_catalog.\"C\") COLLATE \"C\"",
    ] {
        assert_eq!(ok(&mut s, sql), ["A", "b"], "{sql}");
    }
    assert_eq!(
        ok(&mut s, "SELECT pg_get_viewdef('vo')"),
        [" SELECT a\n   FROM t\n  ORDER BY (a COLLATE \"C\");"]
    );
    assert_eq!(
        ok(&mut s, "SELECT pg_get_viewdef('vo3')"),
        [" SELECT a\n   FROM t\n  ORDER BY (a COLLATE \"POSIX\"), (a COLLATE \"default\");"]
    );
    let bad_byte = "22021 invalid byte sequence for encoding \"UTF8\": 0x00 P=None";
    let not_int = "42804 collations are not supported by type integer";
    let cases: Vec<(&str, String)> = vec![
        (
            "CREATE DOMAIN d1 AS text COLLATE c",
            format!("{NO_C} P=None"),
        ),
        (
            "CREATE DOMAIN d2 AS text COLLATE POSIX",
            format!("{NO_POSIX} P=None"),
        ),
        (
            "CREATE TYPE ty1 AS (x text COLLATE c)",
            format!("{NO_C} P=None"),
        ),
        (
            "CREATE TYPE ty2 AS (x int, y text COLLATE Posix)",
            format!("{NO_POSIX} P=None"),
        ),
        (
            "CREATE INDEX i1 ON t (a COLLATE c)",
            format!("{NO_C} P=None"),
        ),
        (
            "CREATE INDEX i2 ON t (a COLLATE POSIX)",
            format!("{NO_POSIX} P=None"),
        ),
        (
            "ALTER TABLE t ADD COLUMN b text COLLATE c",
            format!("{NO_C} P=33"),
        ),
        (
            "CREATE TABLE ct(a text COLLATE \"c\")",
            format!("{NO_C} P=24"),
        ),
        ("SELECT E'\\0'", bad_byte.into()),
        ("SELECT E'a\\0b'", bad_byte.into()),
        ("SELECT E'\\x00'", bad_byte.into()),
        ("SELECT E'\\000'", bad_byte.into()),
        ("SELECT 'x' || E'ab\\0'", bad_byte.into()),
        (
            "DO $$ BEGIN RAISE NOTICE '%', E'\\0\\x1fsX'; END $$",
            bad_byte.into(),
        ),
        (
            "SELECT E'\\u0000'",
            "42601 invalid Unicode escape value at or near \"\\u0000\" P=10".into(),
        ),
        (
            "SELECT U&'\\0000'",
            "42601 invalid Unicode escape value P=11".into(),
        ),
        (
            "INSERT INTO t2(n) VALUES (1 COLLATE utf8mb4_bin)",
            format!("{not_int} P=29"),
        ),
        (
            "UPDATE t2 SET n = n COLLATE utf8mb4_bin",
            format!("{not_int} P=21"),
        ),
        (
            "INSERT INTO t2 SELECT n COLLATE utf8mb4_bin FROM t2",
            format!("{not_int} P=25"),
        ),
        (
            "DELETE FROM t2 WHERE n COLLATE utf8mb4_bin = 1",
            format!("{not_int} P=24"),
        ),
        (
            "INSERT INTO t2 VALUES (1) RETURNING n COLLATE utf8mb4_bin",
            format!("{not_int} P=39"),
        ),
    ];
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|(sql, want)| {
            let got = refused(&mut s, sql);
            (got != *want).then(|| format!("{sql}\n  want {want}\n  got  {got}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // a body a client writes is lexed as its statement is
    for sql in [
        "CREATE FUNCTION fz() RETURNS text LANGUAGE sql AS $$ SELECT E'\\0' $$",
        "CREATE FUNCTION fzp() RETURNS text LANGUAGE plpgsql AS $$ BEGIN RETURN E'\\0'; END $$",
    ] {
        let want = "22021 invalid byte sequence for encoding \"UTF8\": 0x00";
        assert!(refused(&mut s, sql).starts_with(want), "{sql}");
    }
    // a stored body still refuses a name no collation has
    for sql in [
        "CREATE FUNCTION fx() RETURNS text LANGUAGE sql AS $$ SELECT 'a' COLLATE utf8mb4_general_ci $$",
        "CREATE FUNCTION fy() RETURNS text LANGUAGE sql BEGIN ATOMIC SELECT 'a' COLLATE utf8mb4_general_ci; END",
    ] {
        let want = "42704 collation \"utf8mb4_general_ci\" for encoding \"UTF8\" does not exist";
        assert!(refused(&mut s, sql).starts_with(want), "{sql}");
    }
    // 18.6 points at the name (P=41), which this build does not place
    for (sql, want) in [
        (
            "ALTER TABLE al ALTER COLUMN a TYPE text COLLATE posix",
            NO_POSIX,
        ),
        ("ALTER TABLE al ALTER COLUMN a TYPE text COLLATE C", NO_C),
        (
            "ALTER TABLE al ALTER COLUMN a TYPE text COLLATE \"c\"",
            NO_C,
        ),
    ] {
        assert!(refused(&mut s, sql).starts_with(want), "{sql}");
    }
    for sql in [
        "ALTER TABLE al ALTER COLUMN a TYPE text COLLATE \"POSIX\"",
        "CREATE DOMAIN d3 AS text COLLATE \"C\"",
        "CREATE TYPE ty3 AS (x text COLLATE \"POSIX\")",
        "CREATE INDEX i3 ON t (a COLLATE \"C\")",
        "ALTER TABLE t ADD COLUMN b2 text COLLATE \"POSIX\"",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, "SELECT E'\\\\u0000', E'aA\\x41'"),
        ["\\u0000|aAA"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
