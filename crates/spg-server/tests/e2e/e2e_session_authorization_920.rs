//! 9.2.0 — `SET SESSION AUTHORIZATION` switches the session user, and it
//! and `SET ROLE` are settings a transaction keeps or takes back.
//!
//! `SET SESSION AUTHORIZATION` moved only `current_user`; `SET ROLE` and it
//! survived a ROLLBACK, `SET LOCAL ROLE` survived its COMMIT, `SET LOCAL
//! SESSION AUTHORIZATION` was a syntax error, `RESET ALL` reset the role,
//! and `SET LOCAL` outside a transaction block said nothing. `RESET ALL` and
//! `DISCARD ALL` also dropped the mark that a login's password had been
//! checked, so an authenticated role afterwards counted as unverified.
//! Expected values are PostgreSQL 18.6's for the same statements.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const WHO: &str = "SELECT session_user, current_user";

#[test]
fn session_authorization_switches_the_session_user() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let boot = one(&mut s, "SELECT session_user");
    for sql in [
        "CREATE ROLE m1",
        "CREATE ROLE m2",
        "CREATE ROLE g",
        "GRANT g TO m1",
        "CREATE TABLE t (a int)",
        "GRANT SELECT ON t TO g",
        "SET SESSION AUTHORIZATION m1",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, WHO), "m1|m1");
    assert_eq!(one(&mut s, "SELECT count(*) FROM t"), "0");
    ok(&mut s, "SET ROLE g");
    assert_eq!(one(&mut s, WHO), "m1|g");
    ok(&mut s, "RESET ROLE");
    ok(&mut s, "SET SESSION AUTHORIZATION m2");
    assert_eq!(
        err(&mut s, "CREATE TABLE t2 (a int)"),
        "42501 permission denied for schema public"
    );
    ok(&mut s, "RESET SESSION AUTHORIZATION");
    let me = format!("{boot}|{boot}");
    assert_eq!(one(&mut s, WHO), me);
    for sql in ["BEGIN", "SET LOCAL SESSION AUTHORIZATION m2"] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, WHO), "m2|m2");
    ok(&mut s, "COMMIT");
    assert_eq!(one(&mut s, WHO), me);
    for sql in ["BEGIN", "SET SESSION AUTHORIZATION m2", "ROLLBACK"] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, WHO), me);
    for sql in [
        "SET SESSION AUTHORIZATION 'm1'",
        "SET SESSION AUTHORIZATION DEFAULT",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, WHO), me);
    // a session authorization clears the role, and RESET ALL keeps it
    for sql in ["SET ROLE m2", "SET SESSION AUTHORIZATION m1", "RESET ALL"] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, WHO), "m1|m1");
    assert_eq!(one(&mut s, "SHOW session_authorization"), "m1");
    assert_eq!(
        err(&mut s, "SET SESSION AUTHORIZATION nosuch"),
        "22023 role \"nosuch\" does not exist"
    );
    // still m1 after RESET ALL: the session user decides the role
    assert_eq!(
        err(&mut s, &format!("SET ROLE {boot}")),
        format!("42501 permission denied to set role \"{boot}\"")
    );
    // DISCARD ALL goes back to the login
    ok(&mut s, "DISCARD ALL");
    assert_eq!(one(&mut s, WHO), me);
    ok(&mut s, "SET SESSION AUTHORIZATION m1");
    // the login decides who the session may become; the session user, a role
    ok(&mut s, &format!("SET SESSION AUTHORIZATION {boot}"));
    ok(&mut s, "SET SESSION AUTHORIZATION m1");
    assert_eq!(
        err(&mut s, &format!("SET ROLE {boot}")),
        format!("42501 permission denied to set role \"{boot}\"")
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_role_is_a_setting_a_transaction_keeps_or_takes_back() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let boot = one(&mut s, "SELECT session_user");
    ok(&mut s, "CREATE ROLE m1");
    // the login, owning nothing, is still a role while the session is m1
    ok(&mut s, "SET SESSION AUTHORIZATION m1");
    let login = format!("SELECT count(*) FROM pg_roles WHERE rolname = '{boot}'");
    assert_eq!(one(&mut s, &login), "1");
    ok(&mut s, "RESET SESSION AUTHORIZATION");
    let same = "SELECT current_user = session_user";
    for sql in ["BEGIN", "SET ROLE m1", "ROLLBACK"] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, same), "t");
    for sql in ["BEGIN", "SET LOCAL ROLE m1"] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT current_user"), "m1");
    ok(&mut s, "COMMIT");
    assert_eq!(one(&mut s, same), "t");
    for sql in [
        "BEGIN",
        "SET ROLE m1",
        "SAVEPOINT a",
        "RESET ROLE",
        "ROLLBACK TO a",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT current_user"), "m1");
    ok(&mut s, "COMMIT");
    assert_eq!(one(&mut s, "SELECT current_user"), "m1");
    ok(&mut s, "RESET ALL");
    assert_eq!(one(&mut s, same), "f");
    ok(&mut s, "RESET ROLE");
    let warned = vec![(
        "SET LOCAL can only be used in transaction blocks".to_string(),
        String::new(),
    )];
    assert_eq!(notices(&mut s, "SET LOCAL ROLE m1"), warned);
    assert_eq!(one(&mut s, same), "t");
    assert_eq!(notices(&mut s, "SET LOCAL work_mem = '7MB'"), warned);
    assert_eq!(one(&mut s, "SHOW work_mem"), "4MB");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A login whose password was checked stays that role through `RESET ALL`
/// and `DISCARD ALL`, and may not become anyone else.
#[test]
fn an_authenticated_role_stays_itself() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE sec_t (a int)",
        "CREATE ROLE su SUPERUSER",
        "CREATE ROLE m3 LOGIN PASSWORD 'pw'",
    ] {
        ok(&mut s, sql);
    }
    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    let mut m = crate::e2e_scram_client::scram_login(&addr, "m3", "pw");
    let denied = "42501 permission denied for table sec_t";
    for reset in ["RESET ALL", "DISCARD ALL"] {
        assert_eq!(err(&mut m, "SELECT count(*) FROM sec_t"), denied);
        ok(&mut m, reset);
        assert_eq!(
            err(&mut m, "SELECT count(*) FROM sec_t"),
            denied,
            "after {reset}"
        );
    }
    assert_eq!(
        err(&mut m, "SET SESSION AUTHORIZATION su"),
        "42501 permission denied to set session authorization \"su\""
    );
    ok(&mut m, "SET SESSION AUTHORIZATION m3");
    child.kill().unwrap();
    child.wait().unwrap();
}
