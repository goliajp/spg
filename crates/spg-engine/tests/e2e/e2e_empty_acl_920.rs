//! 9.2.0 — an ACL with everything revoked is not one never granted on.
//!
//! Tables, sequences, functions and the database kept one list each and
//! read an empty one as "the default". So `REVOKE ALL … FROM owner` printed
//! NULL, the next GRANT wrote the default back and handed the owner
//! everything again, and an owner who had revoked its own privileges still
//! used them. pg_dump writes exactly `REVOKE ALL …; GRANT SELECT … TO
//! owner;`, so a restore came out with more privileges than its source.
//! `pg_database.datacl` read NULL whatever was granted. Values measured
//! against PostgreSQL 18.6.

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
    ok(&mut e, "CREATE ROLE rbob");
    ok(&mut e, "CREATE ROLE rcar");
    ok(&mut e, "CREATE TABLE rt (a int)");
    ok(&mut e, "ALTER TABLE rt OWNER TO rbob");
    e
}

fn relacl(e: &mut Engine, rel: &str) -> String {
    col(
        e,
        &format!("SELECT relacl FROM pg_class WHERE relname = '{rel}'"),
    )
}

#[test]
fn everything_revoked_is_an_empty_list_and_stays_one() {
    let mut e = seeded();
    ok(&mut e, "REVOKE ALL ON rt FROM rbob");
    assert_eq!(relacl(&mut e, "rt"), "{}");
    ok(&mut e, "GRANT SELECT ON rt TO rbob");
    assert_eq!(relacl(&mut e, "rt"), "{rbob=r/rbob}");
    ok(&mut e, "SET ROLE rbob");
    assert_eq!(col(&mut e, "SELECT count(*) FROM rt"), "0");
    assert_eq!(
        err(&mut e, "INSERT INTO rt VALUES (1)"),
        "42501 permission denied for table rt"
    );
}

#[test]
fn a_revoke_on_a_table_never_granted_on_writes_the_default_out() {
    let mut e = seeded();
    ok(&mut e, "REVOKE SELECT ON rt FROM rcar");
    assert_eq!(relacl(&mut e, "rt"), "{rbob=arwdDxtm/rbob}");
    // A superuser grants in the owner's name.
    ok(&mut e, "GRANT SELECT ON rt TO rcar WITH GRANT OPTION");
    assert_eq!(relacl(&mut e, "rt"), "{rbob=arwdDxtm/rbob,rcar=r*/rbob}");
    // A grant option is passed on in the holder's own name, and only as far
    // as it reaches.
    ok(&mut e, "SET ROLE rcar");
    ok(&mut e, "GRANT SELECT, INSERT ON rt TO PUBLIC");
    ok(&mut e, "RESET ROLE");
    assert_eq!(
        relacl(&mut e, "rt"),
        "{rbob=arwdDxtm/rbob,rcar=r*/rbob,=r/rcar}"
    );
}

#[test]
fn sequences_keep_the_difference_too() {
    let mut e = seeded();
    ok(&mut e, "CREATE SEQUENCE rs");
    ok(&mut e, "ALTER SEQUENCE rs OWNER TO rbob");
    ok(&mut e, "REVOKE USAGE ON SEQUENCE rs FROM rcar");
    assert_eq!(relacl(&mut e, "rs"), "{rbob=rwU/rbob}");
    ok(&mut e, "REVOKE ALL ON SEQUENCE rs FROM rbob");
    assert_eq!(relacl(&mut e, "rs"), "{}");
    ok(&mut e, "SET ROLE rbob");
    assert_eq!(
        err(&mut e, "SELECT nextval('rs')"),
        "42501 permission denied for sequence rs"
    );
    ok(&mut e, "RESET ROLE");
    ok(&mut e, "SET ROLE rcar");
    assert_eq!(
        err(&mut e, "GRANT SELECT ON SEQUENCE rs TO rcar"),
        "42501 permission denied for sequence rs"
    );
}

/// The existence check and the write resolved a sequence's name two ways;
/// one on the search path passed the first and missed the second, and the
/// server aborted.
#[test]
fn a_sequence_found_on_the_search_path_takes_its_grant() {
    let mut e = seeded();
    ok(&mut e, "CREATE SCHEMA s1");
    ok(&mut e, "CREATE SEQUENCE s1.q");
    ok(&mut e, "SET search_path = s1, public");
    ok(&mut e, "GRANT USAGE ON SEQUENCE q TO rcar");
    assert_eq!(relacl(&mut e, "q"), "{admin=rwU/admin,rcar=U/admin}");
}

#[test]
fn a_functions_default_puts_public_first_and_can_be_emptied() {
    let mut e = seeded();
    ok(
        &mut e,
        "CREATE FUNCTION rf() RETURNS int LANGUAGE sql AS 'SELECT 1'",
    );
    ok(&mut e, "ALTER FUNCTION rf() OWNER TO rbob");
    ok(&mut e, "REVOKE EXECUTE ON FUNCTION rf() FROM rcar");
    let proacl = |e: &mut Engine| col(e, "SELECT proacl FROM pg_proc WHERE proname = 'rf'");
    assert_eq!(proacl(&mut e), "{=X/rbob,rbob=X/rbob}");
    ok(&mut e, "GRANT EXECUTE ON FUNCTION rf() TO rcar");
    assert_eq!(proacl(&mut e), "{=X/rbob,rbob=X/rbob,rcar=X/rbob}");
    ok(
        &mut e,
        "REVOKE ALL ON FUNCTION rf() FROM rbob, rcar, PUBLIC",
    );
    assert_eq!(proacl(&mut e), "{}");
    ok(&mut e, "SET ROLE rbob");
    assert_eq!(
        err(&mut e, "SELECT rf()"),
        "42501 permission denied for function rf"
    );
}

#[test]
fn the_database_shows_what_was_granted_on_it() {
    let mut e = seeded();
    let datacl = |e: &mut Engine| {
        col(
            e,
            "SELECT datacl FROM pg_database WHERE datname = current_database()",
        )
    };
    assert_eq!(datacl(&mut e), "NULL");
    ok(&mut e, "REVOKE ALL ON DATABASE spg FROM PUBLIC");
    assert_eq!(datacl(&mut e), "{postgres=CTc/postgres}");
    ok(&mut e, "GRANT CONNECT ON DATABASE spg TO PUBLIC");
    assert_eq!(datacl(&mut e), "{postgres=CTc/postgres,=c/postgres}");
    assert_eq!(
        col(
            &mut e,
            "SELECT has_database_privilege('rcar', 'spg', 'CONNECT'), \
             has_database_privilege('rcar', 'spg', 'TEMPORARY')"
        ),
        "true|false"
    );
}

#[test]
fn all_three_states_survive_a_restart() {
    let mut e = seeded();
    ok(&mut e, "CREATE TABLE never (a int)");
    ok(&mut e, "REVOKE ALL ON rt FROM rbob");
    ok(&mut e, "CREATE SEQUENCE rs");
    ok(&mut e, "GRANT USAGE ON SEQUENCE rs TO rcar");
    ok(&mut e, "REVOKE ALL ON DATABASE spg FROM PUBLIC");
    let before = col(
        &mut e,
        "SELECT relname, relacl FROM pg_class WHERE relname IN ('never', 'rt', 'rs') ORDER BY 1",
    );
    let restored = spg_storage::Catalog::deserialize(&e.catalog().serialize()).expect("round-trip");
    assert_eq!(restored.get("never").unwrap().schema().acl, None);
    assert_eq!(restored.get("rt").unwrap().schema().acl, Some(Vec::new()));
    assert_eq!(
        restored.sequence("rs").unwrap().acl,
        e.catalog().sequence("rs").unwrap().acl
    );
    assert_eq!(restored.database_acl(), e.catalog().database_acl());
    assert!(restored.database_acl().is_some());
    assert_eq!(before, "never|NULL,rs|{admin=rwU/admin,rcar=U/admin},rt|{}");
}
