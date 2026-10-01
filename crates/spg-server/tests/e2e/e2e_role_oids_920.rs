//! 9.2.0 — a role keeps its oid.
//!
//! Roles were numbered by their place in name order each time they were
//! listed, so dropping one moved every role after it: `'r73'::regrole::oid`
//! went from 13 to 12 when `r72` was dropped, and a stored `regrole`, or
//! an owner a client read by oid, then named someone else. On PostgreSQL a
//! role's oid is given when it is made and never changes.

use crate::e2e_drop_column_920::{across_restarts, one, reconnect, start};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

#[test]
fn a_role_keeps_its_oid_when_another_is_dropped() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE r72",
        "CREATE ROLE r73",
        "CREATE TABLE t (r regrole)",
        "INSERT INTO t VALUES ('r73')",
    ] {
        ok(&mut s, sql);
    }
    let r72 = one(&mut s, "SELECT 'r72'::regrole::oid");
    let r73 = one(&mut s, "SELECT 'r73'::regrole::oid");
    ok(&mut s, "DROP ROLE r72");
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, "SELECT 'r73'::regrole::oid"), r73);
        assert_eq!(one(s, "SELECT r FROM t"), "r73");
        assert_eq!(
            one(
                s,
                "SELECT rolname FROM pg_roles WHERE oid = (SELECT r FROM t)"
            ),
            "r73"
        );
    });
    let mut s = reconnect(&dir);
    // a role made later does not take the dropped one's number
    ok(&mut s, "CREATE ROLE r74");
    let r74 = one(&mut s, "SELECT 'r74'::regrole::oid");
    assert!(r74 != r72 && r74 != r73, "{r72} {r73} {r74}");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn roles_made_by_two_transactions_at_once_have_two_oids() {
    let dir = unique_dir();
    let (mut child, mut a) = start(&dir);
    let mut b = connect(&std::fs::read_to_string(dir.join("addr")).unwrap());
    ok(&mut a, "BEGIN");
    ok(&mut a, "CREATE ROLE ra");
    ok(&mut b, "BEGIN");
    ok(&mut b, "CREATE ROLE rb");
    ok(&mut a, "COMMIT");
    ok(&mut b, "COMMIT");
    assert_eq!(
        one(
            &mut a,
            "SELECT count(DISTINCT oid) FROM pg_roles WHERE rolname IN ('ra', 'rb')"
        ),
        "2"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
