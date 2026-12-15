//! 9.2.0 — what a MySQL account without privileges may learn about other
//! accounts' sessions, measured on MySQL 9.7.4 with an account holding no
//! grants: `SHOW PROCESSLIST` and `information_schema.PROCESSLIST` list
//! only the threads of its own account unless it holds PROCESS (here a
//! superuser or a `pg_read_all_stats` member, as for `pg_stat_activity`).
//! A table it may not use is refused with 1142 whether or not it exists,
//! so the refusal does not tell it which tables exist; 1146 is for an
//! account holding the privilege on every table of the database (here a
//! superuser, or `pg_read_all_data` for SELECT). `USE db`, COM_INIT_DB and
//! a database named at login are refused with 1044 to an account holding
//! no privilege in `db`, whether or not it exists; `information_schema` is
//! open to all.

use std::collections::BTreeSet;
use std::net::TcpStream;
use std::time::Duration;

use crate::e2e_mysqlwire_caching_sha2 as my;
use crate::e2e_mysqlwire_query::{err_of, err_parts, exec_ok, query_rows, query_scalar};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

/// A server on both wires with password roles: `a` and `b` plain, `p` in
/// `pg_read_all_stats`, `r` in `pg_read_all_data`, `su` a superuser.
fn server() -> (crate::common::ChildGuard, String) {
    let (child, _, my) = set_up();
    (child, my)
}

/// [`server`], with an open PostgreSQL session of a superuser.
pub(crate) fn set_up() -> (crate::common::ChildGuard, TcpStream, String) {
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
        "CREATE ROLE r LOGIN PASSWORD 'pw'",
        "CREATE ROLE su SUPERUSER LOGIN PASSWORD 'pw'",
        "GRANT pg_read_all_stats TO p",
        "GRANT pg_read_all_data TO r",
    ] {
        ok(&mut s, sql);
    }
    (
        crate::common::ChildGuard(child),
        s,
        addrs.mysqlwire.unwrap(),
    )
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

pub(crate) fn login(addr: &str, user: &str) -> TcpStream {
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

fn denied(user: &str, verb: &str, table: &str) -> (u16, String, String) {
    (
        1142,
        "42000".to_string(),
        format!("{verb} command denied to user '{user}'@'127.0.0.1' for table '{table}'"),
    )
}

fn missing(table: &str) -> (u16, String, String) {
    (
        1146,
        "42S02".to_string(),
        format!("Table '{table}' doesn't exist"),
    )
}

#[test]
fn a_missing_table_is_refused_like_one_the_account_may_not_use() {
    let (_child, addr) = server();
    let mut su = login(&addr, "su");
    exec_ok(&mut su, "CREATE DATABASE t");
    exec_ok(&mut su, "CREATE TABLE t.t1 (a int)");
    exec_ok(&mut su, "GRANT SELECT, INSERT ON t.t1 TO a");

    let mut a = login(&addr, "a");
    assert_eq!(query_scalar(&mut a, "SELECT count(*) FROM t.t1"), "0");
    for (sql, verb, table) in [
        ("SELECT * FROM t.nosuch", "SELECT", "nosuch"),
        ("SELECT * FROM nodb.x", "SELECT", "x"),
        ("INSERT INTO t.nosuch VALUES (1)", "INSERT", "nosuch"),
        (
            "INSERT INTO t.t1 SELECT * FROM t.nosuch",
            "SELECT",
            "nosuch",
        ),
        ("UPDATE t.nosuch SET a = 1", "UPDATE", "nosuch"),
        ("DELETE FROM t.nosuch", "DELETE", "nosuch"),
    ] {
        assert_eq!(err_of(&mut a, sql), denied("a", verb, table), "a: {sql}");
    }
    exec_ok(&mut a, "USE t");
    assert_eq!(
        err_of(&mut a, "SELECT * FROM nosuch"),
        denied("a", "SELECT", "nosuch")
    );

    // SELECT on every table: a missing one is missing, writing it is refused
    let mut r = login(&addr, "r");
    assert_eq!(
        err_of(&mut r, "SELECT * FROM t.nosuch"),
        missing("t.nosuch")
    );
    assert_eq!(
        err_of(&mut r, "INSERT INTO t.nosuch VALUES (1)"),
        denied("r", "INSERT", "nosuch")
    );
    assert_eq!(
        err_of(&mut su, "SELECT * FROM t.nosuch"),
        missing("t.nosuch")
    );
    assert_eq!(err_of(&mut su, "SELECT * FROM nodb.x").0, 1049);
}

fn no_database(user: &str, db: &str) -> (u16, String, String) {
    (
        1044,
        "42000".to_string(),
        format!("Access denied for user '{user}'@'%' to database '{db}'"),
    )
}

/// COM_INIT_DB, what a client's `use` sends.
fn init_db(s: &mut TcpStream, db: &str) -> Vec<u8> {
    let mut payload = vec![0x02];
    payload.extend_from_slice(db.as_bytes());
    my::write_packet(s, 0, &payload);
    my::read_packet(s).1
}

#[test]
fn a_database_is_refused_to_an_account_without_a_privilege_in_it() {
    let (_child, addr) = server();
    let mut su = login(&addr, "su");
    for sql in [
        "CREATE DATABASE t",
        "CREATE TABLE t.t1 (a int)",
        "CREATE DATABASE u",
    ] {
        exec_ok(&mut su, sql);
    }

    let mut a = login(&addr, "a");
    for db in ["t", "nodb", "mysql"] {
        assert_eq!(
            err_of(&mut a, &format!("USE {db}")),
            no_database("a", db),
            "USE {db}"
        );
        assert_eq!(err_parts(&init_db(&mut a, db)), no_database("a", db));
        let (_, reply) = handshake(&addr, "a", db);
        assert_eq!(err_parts(&reply), no_database("a", db), "login to {db}");
    }
    exec_ok(&mut a, "USE information_schema");
    assert_eq!(query_scalar(&mut a, "SELECT 1"), "1");

    // a privilege on one table of t, or CREATE on u, lets a in
    exec_ok(&mut su, "GRANT SELECT ON t.t1 TO a");
    exec_ok(&mut su, "GRANT CREATE ON DATABASE u TO a");
    exec_ok(&mut a, "USE t");
    assert_eq!(query_scalar(&mut a, "SELECT DATABASE()"), "t");
    assert_eq!(init_db(&mut a, "u")[0], 0x00);
    let (mut a_t, reply) = handshake(&addr, "a", "t");
    assert_eq!(reply[0], 0x00, "{reply:?}");
    assert_eq!(query_scalar(&mut a_t, "SELECT DATABASE()"), "t");
    let mut b = login(&addr, "b");
    assert_eq!(err_of(&mut b, "USE u"), no_database("b", "u"));

    // a privilege on every table is one in every database; then a missing
    // database is missing
    let mut r = login(&addr, "r");
    exec_ok(&mut r, "USE u");
    assert_eq!(err_of(&mut r, "USE nodb").0, 1049);
    assert_eq!(err_of(&mut su, "USE nodb").0, 1049);
    exec_ok(&mut su, "USE t");
}
