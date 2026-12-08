//! A `COLLATE` naming no collation, over both protocols, against
//! PostgreSQL 18.6.
//!
//! PostgreSQL resolves the name during parse analysis, so the refusal is
//! 42704 (undefined_object) at the `COLLATE` keyword, a missing schema is
//! 3F000, and an extended Parse already fails with either. SPG refused
//! MySQL's names in its parser as a syntax error (42601) and left every
//! other name to the evaluator, so Parse accepted `COLLATE nope`, a query
//! over an empty table answered no rows, and `ORDER BY a COLLATE
//! utf8mb4_bin` sorted.

use crate::common;
use crate::e2e_error_position_900::{
    PgMessage, field, open, query, read_until_ready, run, send_msg,
};
use std::net::TcpStream;

/// `[SQLSTATE, message, position]` of the ErrorResponse in `msgs`.
fn error_of(msgs: &[PgMessage], sql: &str) -> [String; 3] {
    let e = msgs
        .iter()
        .find(|m| m.ty == b'E')
        .unwrap_or_else(|| panic!("{sql}: answered instead of refusing"));
    (*b"CMP").map(|c| field(&e.body, c).unwrap_or_default())
}

fn parse_only(s: &mut TcpStream, sql: &str) -> Vec<PgMessage> {
    let mut body = vec![0];
    body.extend_from_slice(sql.as_bytes());
    body.extend_from_slice(&[0, 0, 0]);
    send_msg(s, b'P', &body);
    send_msg(s, b'S', &[]);
    read_until_ready(s)
}

fn missing(name: &str) -> String {
    format!("collation \"{name}\" for encoding \"UTF8\" does not exist")
}

fn no_schema() -> String {
    "schema \"nosuchschema\" does not exist".to_string()
}

fn server() -> (common::ChildGuard, TcpStream) {
    let dir = common::tmp_base().join(format!("spg-e2e-nocoll-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE t(a text, n int)");
    run(&mut s, "INSERT INTO t VALUES ('b', 1), ('A', 2)");
    run(&mut s, "CREATE TABLE e(a text)");
    (guard, s)
}

/// What PostgreSQL 18.6 answers each statement with, over a simple Query
/// and at Parse alike: SQLSTATE, message, position.
fn refused_by_analysis() -> Vec<(&'static str, &'static str, String, usize)> {
    vec![
        ("SELECT 'x' COLLATE nope", "42704", missing("nope"), 12),
        ("SELECT 'x' COLLATE \"Nope\"", "42704", missing("Nope"), 12),
        (
            "SELECT 'x' COLLATE utf8mb4_bin",
            "42704",
            missing("utf8mb4_bin"),
            12,
        ),
        (
            "SELECT ('x' COLLATE \"utf8mb4_0900_ai_ci\") AS result",
            "42704",
            missing("utf8mb4_0900_ai_ci"),
            13,
        ),
        (
            "SELECT 'x' COLLATE public.nope",
            "42704",
            missing("public.nope"),
            12,
        ),
        (
            "SELECT 'x' COLLATE public.\"C\"",
            "42704",
            missing("public.C"),
            12,
        ),
        (
            "SELECT 'x' COLLATE nosuchschema.nope",
            "3F000",
            no_schema(),
            12,
        ),
        (
            "SELECT 'x' COLLATE binary",
            "42601",
            "syntax error at or near \"binary\"".to_string(),
            20,
        ),
        (
            "SELECT a FROM t ORDER BY a COLLATE nope",
            "42704",
            missing("nope"),
            28,
        ),
        (
            "SELECT a FROM t ORDER BY a COLLATE utf8mb4_bin",
            "42704",
            missing("utf8mb4_bin"),
            28,
        ),
        (
            "SELECT a FROM t ORDER BY a COLLATE public.nope",
            "42704",
            missing("public.nope"),
            28,
        ),
        (
            "SELECT a FROM t ORDER BY a COLLATE nosuchschema.nope",
            "3F000",
            no_schema(),
            28,
        ),
        // over an empty table: refused before any row is read
        (
            "SELECT a FROM e WHERE a COLLATE nope = 'x'",
            "42704",
            missing("nope"),
            25,
        ),
        (
            "SELECT count(*) FROM e WHERE a COLLATE nope = 'x'",
            "42704",
            missing("nope"),
            32,
        ),
        (
            "INSERT INTO t(a) VALUES ('x' COLLATE nope)",
            "42704",
            missing("nope"),
            30,
        ),
        (
            "UPDATE t SET a = a COLLATE nope",
            "42704",
            missing("nope"),
            20,
        ),
        (
            "DELETE FROM t WHERE a COLLATE nope = 'x'",
            "42704",
            missing("nope"),
            23,
        ),
        (
            "EXPLAIN SELECT 'x' COLLATE nope",
            "42704",
            missing("nope"),
            20,
        ),
        // the type is refused before the name is looked up
        (
            "SELECT n COLLATE nope FROM t",
            "42804",
            "collations are not supported by type integer".to_string(),
            10,
        ),
    ]
}

#[test]
fn an_undefined_collation_is_undefined_object_at_the_clause() {
    let (_guard, mut s) = server();
    for (sql, code, msg, pos) in refused_by_analysis() {
        let want = [code.to_string(), msg, pos.to_string()];
        assert_eq!(error_of(&query(&mut s, sql), sql), want, "{sql} (simple)");
        assert_eq!(
            error_of(&parse_only(&mut s, sql), sql),
            want,
            "{sql} (Parse)"
        );
    }
}

/// A column's COLLATE is resolved when the statement runs, as PostgreSQL
/// runs a utility statement, and the error points at the clause.
#[test]
fn a_column_collation_is_resolved_when_the_table_is_made() {
    let (_guard, mut s) = server();
    for (sql, code, msg, pos) in [
        (
            "CREATE TABLE c1(a text COLLATE nope)",
            "42704",
            missing("nope"),
            24,
        ),
        (
            "CREATE TABLE c4(a text COLLATE nosuchschema.nope)",
            "3F000",
            no_schema(),
            24,
        ),
        (
            "CREATE TABLE d2(a text DEFAULT 'x' COLLATE utf8mb4_bin)",
            "42704",
            missing("utf8mb4_bin"),
            36,
        ),
    ] {
        let want = [code.to_string(), msg, pos.to_string()];
        assert_eq!(error_of(&query(&mut s, sql), sql), want, "{sql}");
    }
}

#[test]
fn collations_that_exist_still_answer() {
    let (_guard, mut s) = server();
    run(
        &mut s,
        "CREATE COLLATION my_ci (provider = icu, locale = 'und')",
    );
    for sql in [
        "SELECT 'x' COLLATE \"C\"",
        "SELECT 'x' COLLATE pg_catalog.\"default\"",
        "SELECT 'x' COLLATE my_ci",
        "SELECT 'x' COLLATE public.my_ci",
        "SELECT a FROM t ORDER BY a COLLATE \"C\"",
        "SELECT a FROM t ORDER BY a COLLATE my_ci",
    ] {
        run(&mut s, sql);
        let msgs = parse_only(&mut s, sql);
        assert!(msgs.iter().any(|m| m.ty == b'1'), "{sql}: Parse refused");
    }
}
