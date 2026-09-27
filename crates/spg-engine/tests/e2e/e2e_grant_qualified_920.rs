//! 9.2.0 — GRANT and REVOKE reach the relation their schema names.
//!
//! The parser dropped a schema qualifier from a GRANT's table or sequence,
//! so `GRANT SELECT ON s1.t` named whatever `t` the search path reached:
//! "does not exist" when none, and public's `t` — a different table — when
//! there was one. Every ACL line pg_dump writes is qualified. Messages
//! measured against PostgreSQL 18.6.

use spg_engine::{Engine, QueryResult};

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}"));
}

fn err(e: &mut Engine, sql: &str) -> String {
    let err = e.execute(sql).expect_err(sql);
    let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
    let msg = msg
        .strip_prefix("eval: type mismatch: ")
        .or_else(|| msg.strip_prefix("unsupported: "))
        .unwrap_or(&msg);
    format!("{code} {msg}")
}

fn col(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}")) {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join(","),
        other => panic!("{sql}: {other:?}"),
    }
}

fn seeded() -> Engine {
    let mut e = Engine::new();
    ok(&mut e, "CREATE ROLE qg");
    ok(&mut e, "CREATE SCHEMA qs");
    ok(&mut e, "CREATE TABLE qs.t (a int)");
    ok(&mut e, "CREATE TABLE t (a int)");
    ok(&mut e, "CREATE SEQUENCE qs.q");
    e
}

const ACLS: &str = "SELECT n.nspname, c.relname, c.relacl FROM pg_class c \
                    JOIN pg_namespace n ON n.oid = c.relnamespace \
                    WHERE c.relname IN ('t', 'q') ORDER BY 1, 2";

#[test]
fn a_qualified_grant_lands_on_that_schemas_relation() {
    let mut e = seeded();
    ok(&mut e, "GRANT SELECT ON qs.t TO qg");
    ok(&mut e, "GRANT USAGE ON SEQUENCE qs.q TO qg");
    assert_eq!(
        col(&mut e, ACLS),
        "public|t|NULL,qs|q|{admin=rwU/admin,qg=U/admin},qs|t|{admin=arwdDxtm/admin,qg=r/admin}"
    );
    ok(&mut e, "REVOKE ALL ON TABLE qs.t FROM qg");
    ok(&mut e, "GRANT INSERT ON qs.t, t TO qg");
    assert_eq!(
        col(&mut e, ACLS),
        "public|t|{admin=arwdDxtm/admin,qg=a/admin},\
         qs|q|{admin=rwU/admin,qg=U/admin},\
         qs|t|{admin=arwdDxtm/admin,qg=a/admin}"
    );
}

#[test]
fn a_missing_schema_or_relation_is_named_as_written() {
    let mut e = seeded();
    assert_eq!(
        err(&mut e, "GRANT SELECT ON TABLE nosuch.t TO qg"),
        "3F000 schema \"nosuch\" does not exist"
    );
    assert_eq!(
        err(&mut e, "GRANT SELECT ON qs.nosuch TO qg"),
        "42P01 relation \"qs.nosuch\" does not exist"
    );
    assert_eq!(
        err(&mut e, "GRANT USAGE ON SEQUENCE qs.nosuch TO qg"),
        "42P01 relation \"qs.nosuch\" does not exist"
    );
    assert_eq!(
        err(&mut e, "GRANT SELECT (zz) ON qs.t TO qg"),
        "42703 column \"zz\" of relation \"t\" does not exist"
    );
}
