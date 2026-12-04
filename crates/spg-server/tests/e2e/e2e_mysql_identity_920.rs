//! 9.2.0 — a MySQL connection that logged in with a password is judged as
//! that account. SPG ran every MySQL-wire session as the default superuser,
//! so grants, row security and the KILL check never applied there and
//! `current_user()` answered `admin`.
//!
//! MySQL 9.7.4, measured with an account holding no grants: `ERROR 1142
//! (42000) SELECT command denied to user 'a'@'127.0.0.1' for table 't1'`
//! (INSERT, UPDATE and DELETE likewise, each naming its own privilege),
//! allowed after `GRANT SELECT`; another account's thread is `ERROR 1095
//! (HY000) You are not owner of thread N` unless the caller holds
//! CONNECTION_ADMIN (here `pg_signal_backend`), and never a superuser's.

use std::net::TcpStream;
use std::time::Duration;

use crate::e2e_mysqlwire_caching_sha2 as my;
use crate::e2e_mysqlwire_query::{err_of, exec_ok, query_scalar};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

/// A server on both wires with password roles: `a` and `b` plain, `c` in
/// `pg_signal_backend`, `su` a superuser.
fn server() -> (crate::common::ChildGuard, String) {
    let dir = unique_dir();
    let (child, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    let mut s = connect(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE ROLE a LOGIN PASSWORD 'pw'",
        "CREATE ROLE b LOGIN PASSWORD 'pw'",
        "CREATE ROLE c LOGIN PASSWORD 'pw'",
        "CREATE ROLE su SUPERUSER LOGIN PASSWORD 'pw'",
        "GRANT pg_signal_backend TO c",
    ] {
        ok(&mut s, sql);
    }
    (crate::common::ChildGuard(child), addrs.mysqlwire.unwrap())
}

/// A MySQL connection logged in with a password.
fn login(addr: &str, user: &str) -> TcpStream {
    let mut s: TcpStream = crate::common::connect_to(addr);
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let (_, greeting) = my::read_packet(&mut s);
    let scramble = my::extract_scramble(&greeting);
    let resp = my::mysql_native_response(&scramble, "pw");
    let payload = my::build_handshake_response(user, &resp, "mysql_native_password");
    my::write_packet(&mut s, 1, &payload);
    let (_, p) = my::read_packet(&mut s);
    assert_eq!(p[0], 0x00, "{user} could not log in: {p:?}");
    s
}

fn denied(verb: &str, table: &str) -> (u16, String, String) {
    (
        1142,
        "42000".to_string(),
        format!("{verb} command denied to user 'a'@'127.0.0.1' for table '{table}'"),
    )
}

#[test]
fn a_mysql_account_without_grants_is_refused_the_table() {
    let (_child, addr) = server();
    let mut su = login(&addr, "su");
    exec_ok(&mut su, "CREATE TABLE t1 (a int)");
    exec_ok(&mut su, "INSERT INTO t1 VALUES (1)");

    let mut a = login(&addr, "a");
    assert_eq!(query_scalar(&mut a, "SELECT current_user()"), "a");
    assert_eq!(query_scalar(&mut su, "SELECT current_user()"), "su");
    for (sql, verb) in [
        ("SELECT * FROM t1", "SELECT"),
        ("INSERT INTO t1 VALUES (2)", "INSERT"),
        ("UPDATE t1 SET a = 3", "UPDATE"),
        ("DELETE FROM t1", "DELETE"),
    ] {
        assert_eq!(err_of(&mut a, sql), denied(verb, "t1"), "{sql}");
    }

    exec_ok(&mut su, "GRANT SELECT ON t1 TO a");
    assert_eq!(query_scalar(&mut a, "SELECT a FROM t1"), "1");
    assert_eq!(
        err_of(&mut a, "INSERT INTO t1 VALUES (2)"),
        denied("INSERT", "t1")
    );
    assert_eq!(query_scalar(&mut su, "SELECT count(*) FROM t1"), "1");
}

#[test]
fn killing_another_accounts_mysql_thread_needs_privileges() {
    let (_child, addr) = server();
    let mut b = login(&addr, "b");
    let mut su = login(&addr, "su");
    let mut a2 = login(&addr, "a");
    let id = |s: &mut TcpStream| query_scalar(s, "SELECT CONNECTION_ID()");
    let (bid, sid, a2id) = (id(&mut b), id(&mut su), id(&mut a2));

    let mut a = login(&addr, "a");
    let not_owner = |n: &str| {
        (
            1095,
            "HY000".to_string(),
            format!("You are not owner of thread {n}"),
        )
    };
    for (sql, n) in [
        (format!("KILL QUERY {bid}"), &bid),
        (format!("KILL {bid}"), &bid),
        (format!("KILL CONNECTION {sid}"), &sid),
    ] {
        assert_eq!(err_of(&mut a, &sql), not_owner(n), "a: {sql}");
    }
    assert_eq!(err_of(&mut a, "KILL 999999").0, 1094);
    let mut c = login(&addr, "c");
    for sql in [format!("KILL QUERY {sid}"), format!("KILL {sid}")] {
        assert_eq!(err_of(&mut c, &sql), not_owner(&sid), "c: {sql}");
    }
    assert_eq!(query_scalar(&mut b, "SELECT 1"), "1");
    assert_eq!(query_scalar(&mut su, "SELECT 1"), "1");
    // the owner may kill its own other session; CONNECTION_ADMIN's stand-in
    // may kill another account's thread
    exec_ok(&mut a, &format!("KILL {a2id}"));
    exec_ok(&mut c, &format!("KILL QUERY {bid}"));
    exec_ok(&mut c, &format!("KILL {bid}"));
}
