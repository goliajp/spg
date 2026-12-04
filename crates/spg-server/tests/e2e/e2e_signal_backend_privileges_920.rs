//! 9.2.0 — `pg_cancel_backend` and `pg_terminate_backend` check who is
//! asking. SPG let any logged-in role cancel or end any connection, a
//! superuser's included.
//!
//! PostgreSQL 18.6, measured with password logins: a role that neither
//! holds the privileges of the target's role nor of `pg_signal_backend` is
//! refused with 42501 and a DETAIL naming the rule, and only a superuser
//! may signal a superuser's connection.

use std::net::TcpStream;

use crate::e2e_scram_client::scram_login;
use crate::e2e_table_locks_920::{connect, err_detail, ok, unique_dir};

const NOT_MEMBER_CANCEL: &str = "Only roles with privileges of the role whose query is being \
     canceled or with privileges of the \"pg_signal_backend\" role may cancel this query.";
const NOT_MEMBER_TERMINATE: &str = "Only roles with privileges of the role whose process is \
     being terminated or with privileges of the \"pg_signal_backend\" role may terminate this \
     process.";
const SUPER_CANCEL: &str = "Only roles with the SUPERUSER attribute may cancel queries of roles \
     with the SUPERUSER attribute.";
const SUPER_TERMINATE: &str = "Only roles with the SUPERUSER attribute may terminate processes \
     of roles with the SUPERUSER attribute.";

/// A server with password roles: `a` plain, `b` the usual
/// target, `c` in `pg_signal_backend`, `m` a member of `b`, `su` a superuser.
fn server() -> (crate::common::ChildGuard, crate::common::ServerAddrs) {
    let dir = unique_dir();
    let (child, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .spawn();
    let mut s = connect(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE ROLE a LOGIN PASSWORD 'pw'",
        "CREATE ROLE b LOGIN PASSWORD 'pw'",
        "CREATE ROLE c LOGIN PASSWORD 'pw'",
        "CREATE ROLE m LOGIN PASSWORD 'pw'",
        "CREATE ROLE su SUPERUSER LOGIN PASSWORD 'pw'",
        "GRANT pg_signal_backend TO c",
        "GRANT b TO m",
    ] {
        ok(&mut s, sql);
    }
    (crate::common::ChildGuard(child), addrs)
}

fn pg_pid(s: &mut TcpStream) -> String {
    ok(s, "SELECT pg_backend_pid()").remove(0)
}

fn refused(code_msg: &str, detail: &str) -> (String, String) {
    (format!("42501 {code_msg}"), detail.to_string())
}

#[test]
fn signalling_another_postgresql_backend_needs_privileges() {
    let (_child, addrs) = server();
    let addr = addrs.pgwire.unwrap();
    let mut b = scram_login(&addr, "b", "pw");
    let mut su = scram_login(&addr, "su", "pw");
    let (bp, sp) = (pg_pid(&mut b), pg_pid(&mut su));

    let mut a = scram_login(&addr, "a", "pw");
    let cancel = refused("permission denied to cancel query", NOT_MEMBER_CANCEL);
    let terminate = refused(
        "permission denied to terminate process",
        NOT_MEMBER_TERMINATE,
    );
    let super_cancel = refused("permission denied to cancel query", SUPER_CANCEL);
    let super_terminate = refused("permission denied to terminate process", SUPER_TERMINATE);
    for (sql, want) in [
        (format!("SELECT pg_cancel_backend({bp})"), &cancel),
        (format!("SELECT pg_terminate_backend({bp})"), &terminate),
        (format!("SELECT pg_cancel_backend({sp})"), &super_cancel),
        (
            format!("SELECT pg_terminate_backend({sp})"),
            &super_terminate,
        ),
    ] {
        assert_eq!(&err_detail(&mut a, &sql), want, "a: {sql}");
    }
    // an id no backend carries is still a warning and `f`, not a refusal
    assert_eq!(ok(&mut a, "SELECT pg_cancel_backend(999999)"), ["f"]);
    // a member of the target's role, and pg_signal_backend, may signal it
    let mut m = scram_login(&addr, "m", "pw");
    assert_eq!(
        ok(&mut m, &format!("SELECT pg_cancel_backend({bp})")),
        ["t"]
    );
    let mut c = scram_login(&addr, "c", "pw");
    assert_eq!(
        ok(&mut c, &format!("SELECT pg_cancel_backend({bp})")),
        ["t"]
    );
    // ... but pg_signal_backend never reaches a superuser
    for (sql, want) in [
        (format!("SELECT pg_cancel_backend({sp})"), &super_cancel),
        (
            format!("SELECT pg_terminate_backend({sp})"),
            &super_terminate,
        ),
    ] {
        assert_eq!(&err_detail(&mut c, &sql), want, "c: {sql}");
    }
    // the refused targets are still there
    assert_eq!(ok(&mut b, "SELECT 1"), ["1"]);
    assert_eq!(ok(&mut su, "SELECT 1"), ["1"]);
    assert_eq!(
        ok(&mut c, &format!("SELECT pg_terminate_backend({bp})")),
        ["t"]
    );
}
