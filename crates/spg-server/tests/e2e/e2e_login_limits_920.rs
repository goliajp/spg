//! 9.2.0 — CONNECTION LIMIT and VALID UNTIL bind a login, and NOLOGIN
//! binds it on every wire.
//!
//! Both were accepted and dropped, so a role limited to no connections
//! logged in, as did one whose password had expired; and a NOLOGIN role
//! was refused only on the PostgreSQL wire. PostgreSQL 18.6, measured
//! over password authentication: `too many connections for role "u"`
//! (53300), a password past VALID UNTIL refused as a wrong one (28P01),
//! a superuser outside every limit. The MySQL wire answers in MySQL's
//! words, the native wire in its own.

use std::net::TcpStream;

use crate::e2e_mysqlwire_caching_sha2 as my;
use crate::e2e_scram_client::try_scram_login;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};
use spg_wire::{Op, build_auth_user, parse_error_response};

/// A server speaking all three wires, with the roles the tests log in as;
/// `hba` is a `pg_hba.conf` for it.
fn server_with(hba: Option<&str>) -> (crate::common::ChildGuard, crate::common::ServerAddrs) {
    let dir = unique_dir();
    let mut b = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .with_mysqlwire();
    if let Some(rules) = hba {
        std::fs::write(dir.join("hba.conf"), rules).unwrap();
        b = b.env("SPG_HBA_FILE", dir.join("hba.conf").to_str().unwrap());
    }
    let (child, addrs) = b.spawn();
    let mut s = connect(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE ROLE u0 LOGIN PASSWORD 'pw' CONNECTION LIMIT 0",
        "CREATE ROLE u1 LOGIN PASSWORD 'pw' CONNECTION LIMIT 1",
        "CREATE ROLE ux LOGIN PASSWORD 'pw' VALID UNTIL '2001-01-01'",
        "CREATE ROLE uf LOGIN PASSWORD 'pw' VALID UNTIL 'infinity'",
        "CREATE ROLE su SUPERUSER LOGIN PASSWORD 'pw' CONNECTION LIMIT 0",
        "CREATE ROLE nl NOLOGIN PASSWORD 'pw'",
    ] {
        ok(&mut s, sql);
    }
    (crate::common::ChildGuard(child), addrs)
}

fn server() -> (crate::common::ChildGuard, crate::common::ServerAddrs) {
    server_with(None)
}

#[test]
fn a_postgresql_login_is_held_to_its_limits() {
    let (_child, addrs) = server();
    let addr = addrs.pgwire.unwrap();
    let login = |user: &str| try_scram_login(&addr, user, "pw").map(|_| ());
    for (user, want) in [
        ("u0", Some("53300 too many connections for role \"u0\"")),
        (
            "ux",
            Some("28P01 password authentication failed for user \"ux\""),
        ),
        ("uf", None),
        ("su", None),
        ("nl", Some("28000 role \"nl\" is not permitted to log in")),
    ] {
        assert_eq!(login(user).err().as_deref(), want, "{user}");
    }
    // one connection at a time, and the next once it has gone
    let first = try_scram_login(&addr, "u1", "pw").unwrap();
    assert_eq!(
        login("u1").unwrap_err(),
        "53300 too many connections for role \"u1\""
    );
    drop(first);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while login("u1").is_err() {
        assert!(
            std::time::Instant::now() < deadline,
            "u1's first connection never went"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// A MySQL login: `None` when accepted, else the error number.
fn mysql_login(addr: &str, user: &str) -> Option<u16> {
    let mut s: TcpStream = crate::common::connect_to(addr);
    s.set_read_timeout(Some(std::time::Duration::from_secs(30)))
        .unwrap();
    let (_, greeting) = my::read_packet(&mut s);
    let scramble = my::extract_scramble(&greeting);
    let resp = my::mysql_native_response(&scramble, "pw");
    let payload = my::build_handshake_response(user, &resp, "mysql_native_password");
    my::write_packet(&mut s, 1, &payload);
    let (_, p) = my::read_packet(&mut s);
    (p[0] == 0xff).then(|| u16::from_le_bytes([p[1], p[2]]))
}

#[test]
fn a_mysql_login_is_held_to_the_same_limits() {
    let (_child, addrs) = server();
    let addr = addrs.mysqlwire.unwrap();
    for (user, want) in [
        ("u0", Some(1226)),
        ("ux", Some(1045)),
        ("uf", None),
        ("su", None),
        ("nl", Some(3118)),
    ] {
        assert_eq!(mysql_login(&addr, user), want, "{user}");
    }
}

#[test]
fn a_native_login_is_held_to_the_same_limits() {
    let (_child, addrs) = server();
    let mut s = crate::e2e_rbac::connect_to(&addrs.native);
    for (user, want) in [
        ("u0", Some("too many connections for role \"u0\"")),
        ("ux", Some("AUTH: invalid credentials")),
        ("uf", None),
        ("nl", Some("role \"nl\" is not permitted to log in")),
    ] {
        crate::e2e_rbac::send(&mut s, &build_auth_user(user, "pw").unwrap());
        let f = crate::e2e_rbac::read_frame(&mut s);
        let got = (f.op == Op::ErrorResponse).then(|| parse_error_response(&f).unwrap());
        assert_eq!(got.as_deref(), want, "{user}");
    }
}

/// No password asked, so VALID UNTIL has nothing to bound; the rest holds.
#[test]
fn a_trusted_login_is_held_to_all_but_valid_until() {
    let (_child, addrs) = server_with(Some("host all all 127.0.0.1/32 trust\n"));
    let addr = addrs.pgwire.unwrap();
    for (user, want) in [
        ("ux", None),
        ("u0", Some("53300 too many connections for role \"u0\"")),
        ("nl", Some("28000 role \"nl\" is not permitted to log in")),
    ] {
        let got = try_scram_login(&addr, user, "").err();
        assert_eq!(got.as_deref(), want, "{user}");
    }
}
