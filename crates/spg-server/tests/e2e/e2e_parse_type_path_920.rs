//! 9.2.0 — a statement prepared with Parse is read again at Bind once the
//! search path reads its type names otherwise, as PostgreSQL 18.6 analyzes
//! a cached statement again after `search_path` changes. With a table
//! `s6.text` a Parse under `search_path = s6, pg_catalog` reads `text` as
//! the table's row type; after `SET search_path = pg_catalog, s6` SPG kept
//! that reading, so `'(1)'::text` stayed the row type, and a statement
//! whose result changed type was not refused. Expected values are
//! PostgreSQL 18.6's.

use crate::common;
use crate::e2e_pg_extended::{
    cells, local_spawn, open, read_until_ready, send_bind_text, send_execute, send_parse,
    send_query, send_sync, unique_tmpdir,
};

fn simple(s: &mut std::net::TcpStream, sql: &str) {
    send_query(s, sql);
    for m in read_until_ready(s) {
        assert_ne!(m.ty, b'E', "{sql}: {}", String::from_utf8_lossy(&m.body));
    }
}

/// The error's `code: message`, or each row's text cells joined with `|`.
fn outcome(s: &mut std::net::TcpStream) -> String {
    let mut rows = Vec::new();
    for m in read_until_ready(s) {
        match m.ty {
            b'E' => {
                let field = |tag: u8| {
                    m.body
                        .split(|b| *b == 0)
                        .find(|f| f.first() == Some(&tag))
                        .map(|f| String::from_utf8_lossy(&f[1..]).into_owned())
                        .unwrap_or_default()
                };
                return format!("{}: {}", field(b'C'), field(b'M'));
            }
            b'D' => rows.push(
                cells(&m.body)
                    .into_iter()
                    .map(|c| c.map_or("NULL".into(), |b| String::from_utf8(b).unwrap()))
                    .collect::<Vec<_>>()
                    .join("|"),
            ),
            _ => {}
        }
    }
    rows.join("\n")
}

fn parse(s: &mut std::net::TcpStream, name: &str, sql: &str) {
    send_parse(s, name, sql);
    send_sync(s);
    assert_eq!(outcome(s), "", "{sql}");
}

fn run(s: &mut std::net::TcpStream, name: &str, params: &[&str]) -> String {
    send_bind_text(s, "", name, params);
    send_execute(s, "");
    send_sync(s);
    outcome(s)
}

#[test]
fn a_parsed_statement_is_read_again_after_the_path_changes() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    simple(&mut s, "CREATE SCHEMA s6");
    simple(&mut s, "CREATE TABLE s6.text (a int)");
    simple(&mut s, "SET search_path = s6, pg_catalog, public");
    let builtin = "SELECT pg_typeof('(1)'::text)::oid::int8 = 25";
    parse(&mut s, "q1", builtin);
    parse(
        &mut s,
        "q2",
        "SELECT pg_typeof($1::text)::oid::int8 = 25, $1::text",
    );
    assert_eq!(run(&mut s, "q1", &[]), "f");
    assert_eq!(run(&mut s, "q2", &["(7)"]), "f|(7)");
    simple(&mut s, "SET search_path = pg_catalog, s6");
    assert_eq!(run(&mut s, "q1", &[]), "t");
    assert_eq!(
        run(&mut s, "q2", &["(7)"]),
        "0A000: cached plan must not change result type"
    );
    parse(&mut s, "q3", "SELECT 'x'::text");
    assert_eq!(run(&mut s, "q3", &[]), "x");
    simple(&mut s, "SET search_path = s6, pg_catalog");
    assert_eq!(
        run(&mut s, "q3", &[]),
        "22P02: malformed record literal: \"x\""
    );
    assert_eq!(run(&mut s, "q1", &[]), "f");
    // a path spelled otherwise that reads the names the same way keeps the statement
    simple(&mut s, "SET search_path = \"s6\", pg_catalog, public");
    assert_eq!(run(&mut s, "q1", &[]), "f");
    // kept, not read again: a type made since does not reach it until the path changes
    parse(
        &mut s,
        "q7",
        "SELECT pg_typeof('[1,2)'::int4range)::oid::int8 = 3904",
    );
    assert_eq!(run(&mut s, "q7", &[]), "t");
    simple(&mut s, "CREATE TABLE s6.int4range (a int)");
    assert_eq!(run(&mut s, "q7", &[]), "t");
    simple(&mut s, "SET search_path = s6, pg_catalog, public");
    assert_eq!(run(&mut s, "q7", &[]), "t");
    simple(&mut s, "SET search_path = s6, pg_catalog");
    assert_eq!(
        run(&mut s, "q7", &[]),
        "22P02: malformed record literal: \"[1,2)\""
    );
}

#[test]
fn a_path_left_and_taken_again_reads_the_statement_again() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    simple(&mut s, "CREATE SCHEMA s");
    simple(&mut s, "SET search_path = s, pg_catalog");
    parse(
        &mut s,
        "q",
        "SELECT pg_typeof('[1,2)'::int4range)::oid::int8 = 3904",
    );
    assert_eq!(run(&mut s, "q", &[]), "t");
    // read again under this path, which shadows nothing either
    simple(&mut s, "SET search_path = pg_catalog, s");
    assert_eq!(run(&mut s, "q", &[]), "t");
    simple(&mut s, "CREATE TABLE s.int4range (a int)");
    assert_eq!(run(&mut s, "q", &[]), "t");
    simple(&mut s, "SET search_path = s, pg_catalog");
    assert_eq!(
        run(&mut s, "q", &[]),
        "22P02: malformed record literal: \"[1,2)\""
    );
}

#[test]
fn a_schema_another_session_drops_and_makes_or_renames_reads_the_statement_again() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    let mut other = open(addrs.pgwire.as_ref().unwrap());
    simple(&mut s, "CREATE SCHEMA s");
    simple(&mut s, "CREATE TABLE s.int4range (a int)");
    simple(&mut s, "SET search_path = s, pg_catalog");
    parse(&mut s, "q", "SELECT pg_typeof('(1)'::int4range)::text");
    assert_eq!(run(&mut s, "q", &[]), "int4range");
    simple(&mut other, "DROP SCHEMA s CASCADE");
    simple(&mut other, "CREATE SCHEMA s");
    assert_eq!(
        run(&mut s, "q", &[]),
        "22P02: malformed range literal: \"(1)\""
    );
    simple(&mut other, "CREATE TABLE s.int4range (a int)");
    parse(&mut s, "r", "SELECT pg_typeof('(1)'::int4range)::text");
    assert_eq!(run(&mut s, "r", &[]), "int4range");
    simple(&mut other, "ALTER SCHEMA s RENAME TO s2");
    assert_eq!(
        run(&mut s, "r", &[]),
        "22P02: malformed range literal: \"(1)\""
    );
}

#[test]
fn a_schema_the_role_loses_usage_on_is_not_searched_for_type_names() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    let mut other = open(addrs.pgwire.as_ref().unwrap());
    simple(&mut s, "CREATE ROLE u");
    simple(&mut s, "CREATE SCHEMA s");
    simple(&mut s, "CREATE TABLE s.int4range (a int)");
    simple(&mut s, "GRANT USAGE ON SCHEMA s TO u");
    simple(&mut s, "SET ROLE u");
    simple(&mut s, "SET search_path = s, pg_catalog");
    let sql = "SELECT pg_typeof('(1)'::int4range)::text";
    parse(&mut s, "q", sql);
    assert_eq!(run(&mut s, "q", &[]), "int4range");
    simple(&mut other, "REVOKE USAGE ON SCHEMA s FROM u");
    let built_in = "22P02: malformed range literal: \"(1)\"";
    assert_eq!(run(&mut s, "q", &[]), built_in);
    send_query(&mut s, sql);
    assert_eq!(outcome(&mut s), built_in);
    simple(&mut other, "GRANT USAGE ON SCHEMA s TO u");
    assert_eq!(run(&mut s, "q", &[]), "int4range");
    send_query(&mut s, sql);
    assert_eq!(outcome(&mut s), "int4range");
}

// PostgreSQL 18.6 keeps such a plan and fails on the dropped type; SPG
// reads the statement again, an intentional difference
#[test]
fn a_parsed_statement_whose_shadowing_type_was_dropped_is_read_again() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    simple(&mut s, "CREATE SCHEMA s7");
    simple(&mut s, "SET search_path = s7, pg_catalog");
    simple(&mut s, "CREATE TABLE s7.int4range (a int)");
    parse(
        &mut s,
        "q1",
        "SELECT pg_typeof(NULL::int4range)::oid::int8 = 3904",
    );
    assert_eq!(run(&mut s, "q1", &[]), "f");
    simple(&mut s, "DROP TABLE s7.int4range");
    assert_eq!(run(&mut s, "q1", &[]), "t");
    assert_eq!(run(&mut s, "q1", &[]), "t");
}
