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

/// Who runs a step: the session that prepared the statement, or another.
#[derive(Clone, Copy)]
enum By {
    Me,
    Other,
}

/// As role `u`, which reads `s.int4range` through whatever `made` gives it,
/// or does not: after each step the prepared statement reads `int4range` as
/// the step says, `t` for the built-in type and `f` for the table's.
fn read_after_each(made: &[&str], at_first: &str, steps: &[(By, &str, &str)]) {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    let mut other = open(addrs.pgwire.as_ref().unwrap());
    for sql in ["CREATE ROLE u", "CREATE ROLE g", "CREATE ROLE v"] {
        simple(&mut s, sql);
    }
    for sql in made {
        simple(&mut s, sql);
    }
    simple(&mut s, "SET ROLE u");
    simple(&mut s, "SET search_path = s, pg_catalog");
    let sql = "SELECT pg_typeof(NULL::int4range)::oid::int8 = 3904";
    parse(&mut s, "q", sql);
    assert_eq!(run(&mut s, "q", &[]), at_first);
    for (nth, (by, step, reads)) in steps.iter().enumerate() {
        match by {
            By::Me => simple(&mut s, step),
            By::Other => simple(&mut other, step),
        }
        assert_eq!(run(&mut s, "q", &[]), *reads, "after step {nth}: {step}");
    }
}

const OF_G: [&str; 3] = [
    "CREATE SCHEMA s",
    "CREATE TABLE s.int4range (a int)",
    "GRANT USAGE ON SCHEMA s TO g",
];
const OF_NOBODY: [&str; 2] = ["CREATE SCHEMA s", "CREATE TABLE s.int4range (a int)"];
const OF_U: [&str; 4] = [
    "CREATE SCHEMA s AUTHORIZATION u",
    "CREATE TABLE s.int4range (a int)",
    "GRANT v TO u WITH INHERIT FALSE, SET TRUE",
    "GRANT CREATE ON DATABASE spg TO u",
];

#[test]
fn a_membership_another_session_takes_or_gives_is_seen_by_a_parsed_statement() {
    let made = [&OF_G[..], &["GRANT g TO u"]].concat();
    let steps = [
        (By::Other, "REVOKE g FROM u", "t"),
        (By::Other, "GRANT g TO u", "f"),
    ];
    read_after_each(&made, "f", &steps);
}

#[test]
fn a_role_another_session_renames_or_drops_is_seen_by_a_parsed_statement() {
    let made = [
        &OF_G[..],
        &["CREATE ROLE h", "GRANT g TO h", "GRANT h TO u"],
    ]
    .concat();
    let steps = [
        (By::Other, "ALTER ROLE g RENAME TO g2", "f"),
        (By::Other, "DROP ROLE h", "t"),
    ];
    read_after_each(&made, "f", &steps);
}

#[test]
fn a_schema_another_session_renames_is_seen_by_a_parsed_statement() {
    let made = [&OF_G[..], &["GRANT g TO u"]].concat();
    let steps = [
        (By::Other, "ALTER SCHEMA s RENAME TO s2", "t"),
        (By::Other, "ALTER SCHEMA s2 RENAME TO s", "f"),
        (By::Other, "REVOKE USAGE ON SCHEMA s FROM g", "t"),
        (By::Other, "GRANT USAGE ON SCHEMA s TO g", "f"),
    ];
    read_after_each(&made, "f", &steps);
}

#[test]
fn an_owner_another_session_gives_a_schema_is_seen_by_a_parsed_statement() {
    let steps = [
        (By::Other, "ALTER SCHEMA s OWNER TO v", "t"),
        (By::Other, "ALTER SCHEMA s OWNER TO u", "f"),
    ];
    read_after_each(&OF_U, "f", &steps);
}

#[test]
fn superuser_another_session_gives_or_takes_is_seen_by_a_parsed_statement() {
    let steps = [
        (By::Other, "ALTER ROLE u SUPERUSER", "f"),
        (By::Other, "ALTER ROLE u NOSUPERUSER", "t"),
    ];
    read_after_each(&OF_NOBODY, "t", &steps);
}

#[test]
fn a_membership_this_session_gives_or_takes_is_seen_by_a_parsed_statement() {
    let made = [&OF_G[..], &["GRANT g TO u WITH ADMIN TRUE, INHERIT FALSE"]].concat();
    let steps = [
        (By::Me, "GRANT g TO u WITH INHERIT TRUE", "f"),
        (By::Me, "REVOKE g FROM u", "t"),
    ];
    read_after_each(&made, "t", &steps);
}

#[test]
fn an_owner_this_session_gives_a_schema_is_seen_by_a_parsed_statement() {
    let undone = "DO $$ BEGIN ALTER SCHEMA s OWNER TO v; RAISE EXCEPTION 'x'; \
                  EXCEPTION WHEN raise_exception THEN NULL; END $$";
    let steps = [
        (By::Me, undone, "f"),
        (By::Me, "ALTER SCHEMA s OWNER TO v", "t"),
    ];
    read_after_each(&OF_U, "f", &steps);
}

#[test]
fn superuser_this_session_gives_up_is_seen_by_a_parsed_statement() {
    let made = [&OF_NOBODY[..], &["ALTER ROLE u SUPERUSER"]].concat();
    let steps = [(By::Me, "ALTER ROLE u NOSUPERUSER", "t")];
    read_after_each(&made, "f", &steps);
}
