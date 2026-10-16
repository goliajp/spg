//! 9.2.0 — a built-in type's name written with a schema other than
//! `pg_catalog` names that schema's type, as on PostgreSQL 18.6.
//!
//! `public.int4` in a column, a cast, a default or a function's argument
//! was read as the built-in integer; PostgreSQL refuses it with `type
//! "public.int4" does not exist` unless the schema has a type of the name.
//! An array's name kept no `[]` in the message, a missing schema was
//! reported as a missing type, and neither carried PostgreSQL's position.
//! Expected values are PostgreSQL 18.6's for the same statements.

use std::io::Write;
use std::net::TcpStream;

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{msg, ok, unique_dir};

/// The error's position field, if it carries one.
pub(crate) fn caret(s: &mut TcpStream, sql: &str) -> Option<String> {
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    let mut out = vec![b'Q'];
    out.extend_from_slice(&((b.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(&b);
    s.write_all(&out).unwrap();
    let mut at = None;
    loop {
        let (ty, body) = msg(s);
        if ty == b'E' {
            at = body
                .split(|b| *b == 0)
                .find(|f| f.first() == Some(&b'P'))
                .map(|f| String::from_utf8_lossy(&f[1..]).into_owned());
        }
        if ty == b'Z' {
            return at;
        }
    }
}

#[test]
fn a_built_in_name_in_another_schema_names_that_schema_s_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want, at) in [
        (
            "CREATE TABLE a1 (x public.int4)",
            "42704 type \"public.int4\" does not exist",
            Some("20"),
        ),
        (
            "CREATE TABLE b1 (x public.text[])",
            "42704 type \"public.text[]\" does not exist",
            Some("20"),
        ),
        (
            "CREATE TABLE b2 (x nosuch[])",
            "42704 type \"nosuch[]\" does not exist",
            Some("20"),
        ),
        (
            "SELECT 1::public.int4",
            "42704 type \"public.int4\" does not exist",
            Some("11"),
        ),
        (
            "SELECT '{1}'::public.int4[]",
            "42704 type \"public.int4[]\" does not exist",
            Some("15"),
        ),
        (
            "SELECT CAST(1 AS public.integer)",
            "42704 type \"public.integer\" does not exist",
            Some("18"),
        ),
        (
            "CREATE TABLE t2 (x int DEFAULT 1::public.int4)",
            "42704 type \"public.int4\" does not exist",
            Some("35"),
        ),
        (
            "CREATE FUNCTION f1(public.int4) RETURNS int LANGUAGE sql AS 'SELECT 1'",
            "42704 type public.int4 does not exist",
            Some("20"),
        ),
        (
            "CREATE FUNCTION f3() RETURNS public.int4 LANGUAGE sql AS 'SELECT 1'",
            "42704 type \"public.int4\" does not exist",
            None,
        ),
        (
            "CREATE TABLE t1 (x s9.nosuch)",
            "3F000 schema \"s9\" does not exist",
            Some("20"),
        ),
        (
            "SELECT 'a'::s9.nosuch",
            "3F000 schema \"s9\" does not exist",
            Some("13"),
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
        assert_eq!(caret(&mut s, sql).as_deref(), at, "{sql}");
    }
    // pg_catalog's are the built-ins, and a schema's own type is found
    ok(
        &mut s,
        "CREATE TABLE a3 (x pg_catalog.int4, y pg_catalog.text)",
    );
    assert_eq!(
        ok(&mut s, "SELECT 1::pg_catalog.int4, 'x'::pg_catalog.text"),
        ["1|x"]
    );
    ok(&mut s, "CREATE DOMAIN public.int4 AS bigint");
    ok(&mut s, "CREATE TABLE b4 (x public.int4)");
    ok(&mut s, "INSERT INTO b4 VALUES (5000000000)");
    assert_eq!(
        ok(
            &mut s,
            "SELECT x, pg_typeof(x), pg_typeof(1::public.int4) FROM b4"
        ),
        ["5000000000|public.int4|public.int4"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
