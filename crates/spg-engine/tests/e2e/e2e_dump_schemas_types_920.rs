//! 9.2.0 — the engine's own dump carries schemas and the types made here.
//!
//! A table outside `public` made the dump fail on its own `SELECT`, with
//! the stored key's separator in the SQL; only `public`'s indexes were
//! written; and no enum, domain or composite type was, so a column of one
//! restored as a missing type. Restoring the dump and dumping again must
//! give the same text, and the data must read back the same.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                let cells: Vec<String> = r
                    .values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect();
                cells.join("|")
            })
            .collect(),
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn a_dump_with_schemas_and_user_types_restores_to_itself() {
    let mut a = Engine::new();
    for sql in [
        "CREATE TYPE mood AS ENUM ('ok', 'sad''s')",
        "CREATE SCHEMA s",
        "CREATE SCHEMA \"Odd\"",
        "CREATE TYPE s.st AS ENUM ('x', 'y')",
        "CREATE DOMAIN pos AS int DEFAULT 1 NOT NULL CHECK (VALUE > 0)",
        "CREATE DOMAIN s.small AS pos CHECK (VALUE < 100)",
        "CREATE DOMAIN md AS mood",
        "CREATE TYPE cp AS (a int, b text, m mood)",
        "CREATE TYPE s.wrap AS (inner_c cp, n s.small)",
        // a domain named before the composite it is declared over
        "CREATE TYPE zc AS (q int)",
        "CREATE DOMAIN a_dom AS zc",
        "CREATE TABLE z (v a_dom)",
        "INSERT INTO z VALUES (ROW(4))",
        "CREATE TABLE t (id int PRIMARY KEY, m mood, x s.st, p pos, c cp, ms mood[], \
         d md, w s.wrap)",
        "INSERT INTO t VALUES (1, 'ok', 'x', 3, ROW(1, 'q', 'sad''s'), \
         ARRAY['ok','sad''s']::mood[], 'ok', ROW(ROW(2,'r','ok'), 5))",
        "CREATE TABLE s.u (k int, v s.st)",
        "INSERT INTO s.u VALUES (7, 'y')",
        "CREATE TABLE \"Odd\".\"T 1\" (k int)",
        "INSERT INTO \"Odd\".\"T 1\" VALUES (9)",
        "CREATE INDEX u_k ON s.u (k)",
        "CREATE VIEW s.vu AS SELECT k FROM s.u",
        "CREATE VIEW vt AS SELECT id, m FROM t",
    ] {
        a.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let dump = a.dump_sql().expect("dump");
    for want in [
        "CREATE SCHEMA s;",
        "CREATE TYPE s.st AS ENUM ('x', 'y');",
        "CREATE DOMAIN s.small AS pos",
        "CREATE TYPE s.wrap AS (inner_c cp, n s.small);",
        "CREATE TABLE \"Odd\".\"T 1\"",
        "CREATE INDEX u_k ON s.u",
        "CREATE VIEW s.vu AS",
    ] {
        assert!(dump.contains(want), "{want} missing from:\n{dump}");
    }
    let mut b = Engine::new();
    for stmt in dump.split(";\n").map(str::trim).filter(|s| !s.is_empty()) {
        b.execute(stmt)
            .unwrap_or_else(|err| panic!("{stmt}: {err}"));
    }
    assert_eq!(b.dump_sql().expect("dump again"), dump);
    for q in [
        "SELECT id, m, x, p, c, ms, d, w FROM t",
        "SELECT * FROM s.u",
        "SELECT * FROM \"Odd\".\"T 1\"",
        "SELECT * FROM s.vu",
        "SELECT * FROM vt",
        "SELECT v FROM z",
        "SELECT indexname FROM pg_indexes WHERE schemaname = 's'",
    ] {
        assert_eq!(rows(&mut b, q), rows(&mut a, q), "{q}");
    }
}
