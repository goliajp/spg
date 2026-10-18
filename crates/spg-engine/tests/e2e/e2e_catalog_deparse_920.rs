//! 9.2.0 — CHECK constraints read back as PostgreSQL 18.6's catalog deparse
//! writes them, through pg_get_constraintdef (plain and pretty) and
//! pg_get_expr(conbin): a CASE on lines of its own with each WHEN and the
//! ELSE indented, a missing ELSE as a typed NULL, an array constant
//! compared with ANY typed as an array of the column's type, a literal
//! beside a COLLATE typed as the collated column, and a CHECK over one
//! column named after it whatever collation it names.
//!
//! Each statement's expected text is PostgreSQL 18.6's output for it, as
//! psql prints it unaligned: rows `|`-joined with `t` / `f` and NULL empty,
//! an error as `ERROR:  <SQLSTATE>: <message>`, a command by its tag.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn shown(v: &Value<'_>) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
        other => spg_engine::eval::value_to_text(other),
    }
}

/// The message, without the object fields the wire sends apart.
fn text(msg: &str) -> String {
    msg.split('\n')
        .map(|l| spg_engine::error_fields::take_named(l).0)
        .collect::<Vec<_>>()
        .join("\n")
}

fn run(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| r.values.iter().map(shown).collect::<Vec<_>>().join("|"))
            .collect::<Vec<_>>()
            .join("\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            let msg = msg.strip_prefix("parse: ").unwrap_or(&msg).to_string();
            format!("ERROR:  {code}: {}", text(&msg))
        }
    }
}

fn replay(cases: &[(&str, &str)]) -> Engine {
    let mut e = Engine::new();
    for (sql, want) in cases {
        let got = run(&mut e, sql);
        let tag = want.starts_with(|c: char| c.is_ascii_uppercase())
            && want
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == ' ');
        if tag {
            assert!(!got.starts_with("ERROR"), "{sql}: {got}");
        } else {
            assert_eq!(&got, want, "{sql}");
        }
    }
    e
}

#[test]
fn checks_read_back_as_postgres_deparses_them() {
    replay(CASES);
}

const CASES: &[(&str, &str)] = &[
    (
        "CREATE TABLE d (a int, b text, c int, v varchar(10), n numeric, ts timestamp)",
        "CREATE TABLE",
    ),
    (
        "ALTER TABLE d ADD CONSTRAINT k1 CHECK (CASE WHEN a > 1 THEN true ELSE false END)",
        "ALTER TABLE",
    ),
    (
        "ALTER TABLE d ADD CONSTRAINT k2 CHECK (CASE a WHEN 1 THEN b = 'x' WHEN 2 THEN b = 'y' END)",
        "ALTER TABLE",
    ),
    (
        "ALTER TABLE d ADD CONSTRAINT k3 CHECK (a > 0 AND CASE WHEN c IS NULL THEN 0 ELSE c END > 1)",
        "ALTER TABLE",
    ),
    (
        "ALTER TABLE d ADD CONSTRAINT k4 CHECK (CASE WHEN a > 1 THEN CASE WHEN c > 1 THEN true END END)",
        "ALTER TABLE",
    ),
    (
        "ALTER TABLE d ADD CONSTRAINT k5 CHECK (a = ANY ('{1,2}'))",
        "ALTER TABLE",
    ),
    (
        "ALTER TABLE d ADD CONSTRAINT k6 CHECK (b = ANY ('{x,y}'))",
        "ALTER TABLE",
    ),
    (
        "ALTER TABLE d ADD CONSTRAINT k7 CHECK (v = ANY ('{x,y}'))",
        "ALTER TABLE",
    ),
    (
        "ALTER TABLE d ADD CONSTRAINT k8 CHECK (a <> ALL ('{1,2}'::int[]))",
        "ALTER TABLE",
    ),
    (
        "ALTER TABLE d ADD CONSTRAINT k9 CHECK ((b COLLATE \"C\") = 'x')",
        "ALTER TABLE",
    ),
    (
        "ALTER TABLE d ADD CONSTRAINT k17 CHECK (a IN (1, 2) AND b IN ('x'))",
        "ALTER TABLE",
    ),
    (
        "ALTER TABLE d ADD CONSTRAINT k18 CHECK (n = ANY ('{1.5,2}'))",
        "ALTER TABLE",
    ),
    (
        "SELECT conname, pg_get_constraintdef(oid), pg_get_expr(conbin, conrelid) FROM pg_constraint WHERE conrelid = 'd'::regclass ORDER BY conname COLLATE \"C\"",
        "k1|CHECK (\nCASE\n    WHEN (a > 1) THEN true\n    ELSE false\nEND)|\nCASE\n    WHEN (a > 1) THEN true\n    ELSE false\nEND\nk17|CHECK (((a = ANY (ARRAY[1, 2])) AND (b = 'x'::text)))|((a = ANY (ARRAY[1, 2])) AND (b = 'x'::text))\nk18|CHECK ((n = ANY ('{1.5,2}'::numeric[])))|(n = ANY ('{1.5,2}'::numeric[]))\nk2|CHECK (\nCASE a\n    WHEN 1 THEN (b = 'x'::text)\n    WHEN 2 THEN (b = 'y'::text)\n    ELSE NULL::boolean\nEND)|\nCASE a\n    WHEN 1 THEN (b = 'x'::text)\n    WHEN 2 THEN (b = 'y'::text)\n    ELSE NULL::boolean\nEND\nk3|CHECK (((a > 0) AND (\nCASE\n    WHEN (c IS NULL) THEN 0\n    ELSE c\nEND > 1)))|((a > 0) AND (\nCASE\n    WHEN (c IS NULL) THEN 0\n    ELSE c\nEND > 1))\nk4|CHECK (\nCASE\n    WHEN (a > 1) THEN\n    CASE\n        WHEN (c > 1) THEN true\n        ELSE NULL::boolean\n    END\n    ELSE NULL::boolean\nEND)|\nCASE\n    WHEN (a > 1) THEN\n    CASE\n        WHEN (c > 1) THEN true\n        ELSE NULL::boolean\n    END\n    ELSE NULL::boolean\nEND\nk5|CHECK ((a = ANY ('{1,2}'::integer[])))|(a = ANY ('{1,2}'::integer[]))\nk6|CHECK ((b = ANY ('{x,y}'::text[])))|(b = ANY ('{x,y}'::text[]))\nk7|CHECK (((v)::text = ANY ('{x,y}'::text[])))|((v)::text = ANY ('{x,y}'::text[]))\nk8|CHECK ((a <> ALL ('{1,2}'::integer[])))|(a <> ALL ('{1,2}'::integer[]))\nk9|CHECK (((b COLLATE \"C\") = 'x'::text))|((b COLLATE \"C\") = 'x'::text)",
    ),
    (
        "SELECT conname, pg_get_constraintdef(oid, true) FROM pg_constraint WHERE conrelid = 'd'::regclass ORDER BY conname COLLATE \"C\"",
        "k1|CHECK (\nCASE\n    WHEN a > 1 THEN true\n    ELSE false\nEND)\nk17|CHECK ((a = ANY (ARRAY[1, 2])) AND b = 'x'::text)\nk18|CHECK (n = ANY ('{1.5,2}'::numeric[]))\nk2|CHECK (\nCASE a\n    WHEN 1 THEN b = 'x'::text\n    WHEN 2 THEN b = 'y'::text\n    ELSE NULL::boolean\nEND)\nk3|CHECK (a > 0 AND\nCASE\n    WHEN c IS NULL THEN 0\n    ELSE c\nEND > 1)\nk4|CHECK (\nCASE\n    WHEN a > 1 THEN\n    CASE\n        WHEN c > 1 THEN true\n        ELSE NULL::boolean\n    END\n    ELSE NULL::boolean\nEND)\nk5|CHECK (a = ANY ('{1,2}'::integer[]))\nk6|CHECK (b = ANY ('{x,y}'::text[]))\nk7|CHECK (v::text = ANY ('{x,y}'::text[]))\nk8|CHECK (a <> ALL ('{1,2}'::integer[]))\nk9|CHECK ((b COLLATE \"C\") = 'x'::text)",
    ),
];
