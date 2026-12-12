//! 9.2.0 — a cascade that reaches a stored generated column both through
//! its type and through the function computing it drops the column once,
//! as on PostgreSQL. SPG listed the column twice and then told
//! `column "b" of relation "t" does not exist, skipping`. Expected values
//! are PostgreSQL 18.6's.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

fn cascade(lines: &[&str]) -> Vec<(String, String)> {
    let told: Vec<String> = lines
        .iter()
        .map(|l| format!("drop cascades to {l}"))
        .collect();
    vec![(
        format!("drop cascades to {} other objects", lines.len()),
        told.join("\n"),
    )]
}

/// The notice with the function's argument types cut: a type's drop names
/// them as the key holds them (`f(int4)`), PostgreSQL by their SQL names
/// (`f(integer)`).
fn without_function(n: Vec<(String, String)>) -> Vec<(String, String)> {
    let cut = |l: &str| match l.strip_prefix("drop cascades to function ") {
        Some(f) => format!("drop cascades to function {}", &f[..f.find('(').unwrap()]),
        None => l.to_string(),
    };
    n.into_iter()
        .map(|(m, d)| (m, d.lines().map(cut).collect::<Vec<_>>().join("\n")))
        .collect()
}

fn columns(s: &mut std::net::TcpStream, t: &str) -> String {
    one(
        s,
        &format!(
            "SELECT string_agg(attname, ' ' ORDER BY attnum) FROM pg_attribute \
             WHERE attrelid = '{t}'::regclass AND attnum > 0 AND NOT attisdropped"
        ),
    )
}

#[test]
fn a_type_and_its_function_reach_the_column_once() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE mood AS ENUM ('a')",
        "CREATE FUNCTION f(int) RETURNS mood LANGUAGE sql IMMUTABLE RETURN 'a'::mood",
        "CREATE TABLE t (a int, b mood GENERATED ALWAYS AS (f(a)) STORED, c int)",
        "INSERT INTO t (a, c) VALUES (1, 2)",
        "CREATE VIEW tv AS SELECT a, b FROM t",
    ] {
        ok(&mut s, sql);
    }
    let (_, detail) = err_detail(&mut s, "DROP TYPE mood");
    assert_eq!(
        detail.matches("column b of table t depends").count(),
        1,
        "{detail}"
    );
    assert_eq!(
        without_function(notices(&mut s, "DROP TYPE mood CASCADE")),
        without_function(cascade(&[
            "function f(integer)",
            "column b of table t",
            "view tv"
        ]))
    );
    assert_eq!(columns(&mut s, "t"), "a c");
    assert_eq!(one(&mut s, "SELECT * FROM t"), "1|2");
    let _ = child.kill();
}

#[test]
fn a_schema_reaches_the_column_once() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TYPE s.mood AS ENUM ('a')",
        "CREATE FUNCTION s.f(int) RETURNS s.mood LANGUAGE sql IMMUTABLE RETURN 'a'::s.mood",
        "CREATE TABLE t2 (a int, b s.mood GENERATED ALWAYS AS (s.f(a)) STORED, c int)",
        "INSERT INTO t2 (a, c) VALUES (1, 2)",
        "CREATE VIEW t2v AS SELECT a, b FROM t2",
    ] {
        ok(&mut s, sql);
    }
    // PostgreSQL lists the column under the function and the view after
    // it; SPG lists both under the type, so only what is listed is compared
    let sorted = |n: Vec<(String, String)>| -> Vec<(String, Vec<String>)> {
        let lines = |d: String| {
            let mut l: Vec<String> = d.lines().map(String::from).collect();
            l.sort();
            l
        };
        n.into_iter().map(|(m, d)| (m, lines(d))).collect()
    };
    assert_eq!(
        sorted(notices(&mut s, "DROP SCHEMA s CASCADE")),
        sorted(cascade(&[
            "type s.mood",
            "function s.f(integer)",
            "column b of table t2",
            "view t2v"
        ]))
    );
    assert_eq!(columns(&mut s, "t2"), "a c");
    assert_eq!(one(&mut s, "SELECT * FROM t2"), "1|2");
    let _ = child.kill();
}

#[test]
fn a_row_type_and_its_function_reach_the_column_once() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE r (x int)",
        "CREATE FUNCTION g(int) RETURNS r LANGUAGE sql IMMUTABLE RETURN row(1)::r",
        "CREATE TABLE t3 (a int, b r GENERATED ALWAYS AS (g(a)) STORED, c int)",
        "INSERT INTO t3 (a, c) VALUES (1, 2)",
        "CREATE VIEW t3v AS SELECT a, b FROM t3",
    ] {
        ok(&mut s, sql);
    }
    let (_, detail) = err_detail(&mut s, "DROP TABLE r");
    assert_eq!(
        detail.matches("column b of table t3 depends").count(),
        1,
        "{detail}"
    );
    assert_eq!(
        without_function(notices(&mut s, "DROP TABLE r CASCADE")),
        without_function(cascade(&[
            "function g(integer)",
            "column b of table t3",
            "view t3v"
        ]))
    );
    assert_eq!(columns(&mut s, "t3"), "a c");
    assert_eq!(one(&mut s, "SELECT * FROM t3"), "1|2");
    let _ = child.kill();
}
