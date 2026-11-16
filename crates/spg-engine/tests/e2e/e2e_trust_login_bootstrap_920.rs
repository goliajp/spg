//! A trust login under a name no `CREATE ROLE` declared. PostgreSQL's
//! official image creates its one superuser under the name it is given
//! and numbers it 10, so a server reached as `bench` lists `bench` at oid
//! 10, owns the system schemas by it, and has no `postgres` role at all.

use spg_engine::{Engine, QueryResult};

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
}

fn rows(e: &mut Engine, sql: &str) -> Vec<Vec<String>> {
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect()
            })
            .collect(),
        other => panic!("{sql}: {other:?}"),
    }
}

const ROLES: &str =
    "SELECT oid::text, rolname FROM pg_roles WHERE rolname NOT LIKE 'pg\\_%' ORDER BY oid";

#[test]
fn an_undeclared_login_is_the_bootstrap_superuser() {
    let mut e = Engine::new();
    e.set_session_user("bench");
    assert_eq!(rows(&mut e, ROLES), vec![vec!["10", "bench"]]);
    assert_eq!(
        rows(
            &mut e,
            "SELECT nspowner::regrole::text FROM pg_namespace WHERE nspname = 'pg_catalog'"
        ),
        vec![vec!["bench"]]
    );
    ok(&mut e, "CREATE TABLE t (a int)");
    assert_eq!(
        rows(
            &mut e,
            "SELECT relowner::text FROM pg_class WHERE relname = 't'"
        ),
        vec![vec!["10"]]
    );
}

#[test]
fn a_declared_login_keeps_its_own_oid() {
    let mut e = Engine::new();
    ok(&mut e, "CREATE ROLE u LOGIN");
    e.set_session_user("u");
    let listed = rows(&mut e, ROLES);
    assert_eq!(listed[0], vec!["10", "postgres"]);
    assert_eq!(listed.iter().filter(|r| r[1] == "u").count(), 1);
    assert_ne!(listed.iter().find(|r| r[1] == "u").unwrap()[0], "10");
}

#[test]
fn a_declared_superuser_outranks_the_login() {
    let mut e = Engine::new();
    ok(&mut e, "CREATE ROLE boss SUPERUSER LOGIN");
    e.set_session_user("bench");
    let listed = rows(&mut e, ROLES);
    assert_eq!(listed[0], vec!["10", "boss"]);
    assert!(listed.iter().any(|r| r[1] == "bench" && r[0] != "10"));
}

#[test]
fn the_trust_login_holds_what_a_superuser_holds() {
    let mut e = Engine::new();
    e.set_session_user("bench");
    for sql in [
        "CREATE ROLE c71u",
        "CREATE DOMAIN c71d AS int",
        "ALTER DOMAIN c71d OWNER TO c71u",
        "REVOKE USAGE ON TYPE c71d FROM PUBLIC",
        "CREATE FUNCTION c71f() RETURNS int LANGUAGE sql AS 'select 7'",
        "ALTER FUNCTION c71f() OWNER TO c71u",
        "REVOKE EXECUTE ON FUNCTION c71f() FROM PUBLIC",
    ] {
        ok(&mut e, sql);
    }
    assert_eq!(
        rows(
            &mut e,
            "SELECT has_type_privilege('bench', 'c71d', 'USAGE')::text, \
             has_table_privilege('bench', 'pg_authid', 'UPDATE')::text"
        ),
        vec![vec!["true", "true"]]
    );
    assert_eq!(rows(&mut e, "SELECT c71f()"), vec![vec!["7"]]);
}
