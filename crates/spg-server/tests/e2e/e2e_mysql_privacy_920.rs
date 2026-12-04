//! 9.2.0 — what a MySQL account without privileges may learn about other
//! accounts' sessions, measured on MySQL 9.7.4 with an account holding no
//! grants: `SHOW PROCESSLIST` and `information_schema.PROCESSLIST` list
//! only the threads of its own account unless it holds PROCESS (here a
//! superuser or a `pg_read_all_stats` member, as for `pg_stat_activity`).

use std::collections::BTreeSet;
use std::net::TcpStream;
use std::time::Duration;

use crate::e2e_mysqlwire_caching_sha2 as my;
use crate::e2e_mysqlwire_query::{query_rows, query_scalar};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

/// A server on both wires with password roles: `a` and `b` plain, `p` in
/// `pg_read_all_stats`, `su` a superuser.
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
        "CREATE ROLE p LOGIN PASSWORD 'pw'",
        "CREATE ROLE su SUPERUSER LOGIN PASSWORD 'pw'",
        "GRANT pg_read_all_stats TO p",
    ] {
        ok(&mut s, sql);
    }
    (crate::common::ChildGuard(child), addrs.mysqlwire.unwrap())
}

/// The server's first reply to a password login naming `db` (none when
/// empty), and the connection.
fn handshake(addr: &str, user: &str, db: &str) -> (TcpStream, Vec<u8>) {
    let mut s: TcpStream = crate::common::connect_to(addr);
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let (_, greeting) = my::read_packet(&mut s);
    let scramble = my::extract_scramble(&greeting);
    let resp = my::mysql_native_response(&scramble, "pw");
    let mut caps: u32 = 0x0000_0200 | 0x0000_8000 | 0x0008_0000;
    if !db.is_empty() {
        caps |= 0x0000_0008;
    }
    let mut payload = Vec::new();
    payload.extend_from_slice(&caps.to_le_bytes());
    payload.extend_from_slice(&16_777_215u32.to_le_bytes());
    payload.push(0xff);
    payload.extend_from_slice(&[0u8; 23]);
    payload.extend_from_slice(user.as_bytes());
    payload.push(0);
    payload.push(resp.len() as u8);
    payload.extend_from_slice(&resp);
    if !db.is_empty() {
        payload.extend_from_slice(db.as_bytes());
        payload.push(0);
    }
    payload.extend_from_slice(b"mysql_native_password\0");
    my::write_packet(&mut s, 1, &payload);
    let (_, reply) = my::read_packet(&mut s);
    (s, reply)
}

fn login(addr: &str, user: &str) -> TcpStream {
    let (s, reply) = handshake(addr, user, "");
    assert_eq!(reply[0], 0x00, "{user} could not log in: {reply:?}");
    s
}

/// The distinct `User` values of a processlist query, and its row count.
fn users(s: &mut TcpStream, sql: &str, column: usize) -> (BTreeSet<String>, usize) {
    let rows = query_rows(s, sql);
    let names = rows
        .iter()
        .map(|r| r[column].clone().unwrap_or_default())
        .collect();
    (names, rows.len())
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

#[test]
fn an_account_without_process_lists_only_its_own_threads() {
    let (_child, addr) = server();
    let _su = login(&addr, "su");
    let _b = login(&addr, "b");
    let _a_other = login(&addr, "a");
    let mut a = login(&addr, "a");
    assert_eq!(
        users(&mut a, "SHOW PROCESSLIST", 1),
        (set(&["a"]), 2),
        "a sees only its account's two threads"
    );
    assert_eq!(
        users(
            &mut a,
            "SELECT ID, USER, INFO FROM information_schema.processlist",
            1
        ),
        (set(&["a"]), 2)
    );
    assert_eq!(
        query_scalar(
            &mut a,
            "SELECT count(*) FROM information_schema.processlist"
        ),
        "2"
    );

    // PROCESS's stand-ins see every account's threads
    for who in ["p", "su"] {
        let mut s = login(&addr, who);
        for (sql, column) in [
            ("SHOW PROCESSLIST", 1),
            ("SELECT ID, USER FROM information_schema.processlist", 1),
        ] {
            let (seen, _) = users(&mut s, sql, column);
            assert!(
                set(&["a", "b", "su", who]).is_subset(&seen),
                "{who}: {sql}: {seen:?}"
            );
        }
    }
}
