//! 9.2.0 — DDL another connection commits survives a transaction's
//! COMMIT.
//!
//! A transaction that ran DDL installed its copy of the catalog's
//! registries whole, so a function, a schema, a comment, a role setting,
//! a GRANT on a schema, a role or a membership another connection
//! committed while it ran vanished at its COMMIT — and came back after a
//! restart, when the log replayed both. PostgreSQL 18.6 keeps them all.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn unique_dir() -> PathBuf {
    let nanos = crate::common::unique_nanos();
    let p = common::tmp_base().join(format!("spg-concurrent-ddl-920-{nanos}"));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn msg(s: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut h = [0u8; 5];
    s.read_exact(&mut h).expect("pg header");
    let len = u32::from_be_bytes([h[1], h[2], h[3], h[4]]) as usize;
    let mut body = vec![0u8; len.saturating_sub(4)];
    if !body.is_empty() {
        s.read_exact(&mut body).expect("pg body");
    }
    (h[0], body)
}

fn connect(addr: &str) -> TcpStream {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let mut body = 196_608u32.to_be_bytes().to_vec();
    body.extend_from_slice(b"user\0bench\0\0");
    let mut out = ((body.len() + 4) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
    while msg(&mut s).0 != b'Z' {}
    s
}

/// Simple query: every row as `a|b|…`, or the error as `CODE message`.
fn q(s: &mut TcpStream, sql: &str) -> Result<Vec<String>, String> {
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    let mut out = vec![b'Q'];
    out.extend_from_slice(&((b.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(&b);
    s.write_all(&out).unwrap();
    let (mut rows, mut err) = (Vec::new(), None);
    loop {
        let (ty, body) = msg(s);
        match ty {
            b'D' => {
                let n = u16::from_be_bytes([body[0], body[1]]) as usize;
                let (mut at, mut cells) = (2, Vec::with_capacity(n));
                for _ in 0..n {
                    let len =
                        i32::from_be_bytes([body[at], body[at + 1], body[at + 2], body[at + 3]]);
                    at += 4;
                    if len < 0 {
                        cells.push("NULL".to_string());
                    } else {
                        let len = len as usize;
                        cells.push(String::from_utf8_lossy(&body[at..at + len]).into_owned());
                        at += len;
                    }
                }
                rows.push(cells.join("|"));
            }
            b'E' => {
                let (mut code, mut text) = (String::new(), String::new());
                for field in body.split(|b| *b == 0) {
                    match field.first() {
                        Some(b'C') => code = String::from_utf8_lossy(&field[1..]).into_owned(),
                        Some(b'M') => text = String::from_utf8_lossy(&field[1..]).into_owned(),
                        _ => {}
                    }
                }
                err = Some(format!("{code} {text}"));
            }
            b'Z' => return err.map_or(Ok(rows), Err),
            _ => {}
        }
    }
}

fn ok(s: &mut TcpStream, sql: &str) -> Vec<String> {
    q(s, sql).unwrap_or_else(|e| panic!("{sql}: {e}"))
}

fn spawn(dir: &Path) -> (std::process::Child, String) {
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .spawn();
    (child, addrs.pgwire.expect("pgwire"))
}

const CHECKS: &[(&str, &str)] = &[
    (
        "CREATE SCHEMA cs",
        "SELECT count(*) FROM pg_namespace WHERE nspname = 'cs'",
    ),
    (
        "CREATE FUNCTION cf() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "SELECT count(*) FROM pg_proc WHERE proname = 'cf'",
    ),
    (
        "CREATE ROLE cr",
        "SELECT count(*) FROM pg_roles WHERE rolname = 'cr'",
    ),
    ("GRANT cg TO ch", "SELECT count(*) FROM pg_auth_members"),
    (
        "GRANT CREATE ON SCHEMA public TO cg",
        "SELECT count(*) FROM pg_namespace WHERE nspname = 'public' AND nspacl::text LIKE '%cg=%'",
    ),
    (
        "GRANT USAGE ON SCHEMA cs TO ch",
        "SELECT count(*) FROM pg_namespace WHERE nspname = 'cs' AND nspacl::text LIKE '%ch=U/%'",
    ),
    (
        "ALTER SCHEMA cs OWNER TO cg",
        "SELECT count(*) FROM pg_namespace n JOIN pg_roles r ON r.oid = n.nspowner \
         WHERE nspname = 'cs' AND rolname = 'cg'",
    ),
    (
        "COMMENT ON TABLE cc IS 'kept'",
        "SELECT count(*) FROM pg_description d JOIN pg_class c ON c.oid = d.objoid WHERE c.relname = 'cc'",
    ),
    (
        "ALTER ROLE cg SET work_mem = '8MB'",
        "SELECT count(*) FROM pg_db_role_setting",
    ),
];

fn neighbours_survive(hold: &str, own: &str) {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let mut server = common::ChildGuard(child);
    let mut s = connect(&addr);
    for sql in [
        "CREATE ROLE cg",
        "CREATE ROLE ch",
        "CREATE TABLE cc (a int)",
    ] {
        ok(&mut s, sql);
    }
    let mut a = connect(&addr);
    ok(&mut a, "BEGIN");
    ok(&mut a, hold);
    for (ddl, _) in CHECKS {
        ok(&mut s, ddl);
    }
    ok(&mut a, "COMMIT");
    let check = |s: &mut TcpStream| {
        for (ddl, check) in CHECKS {
            assert_eq!(ok(s, check), ["1"], "{ddl} under {hold}");
        }
        assert_eq!(ok(s, own), ["1"], "the transaction's own {hold}");
    };
    check(&mut s);
    drop((s, a));
    server.0.kill().expect("kill -9");
    let _ = server.0.wait();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    check(&mut connect(&addr));
}

#[test]
fn a_neighbours_ddl_survives_a_commit_that_ran_ddl() {
    neighbours_survive(
        "CREATE TABLE ct (a int)",
        "SELECT count(*) FROM pg_class WHERE relname = 'ct'",
    );
}

#[test]
fn a_neighbours_roles_survive_a_commit_that_ran_role_ddl() {
    neighbours_survive(
        "CREATE ROLE cx",
        "SELECT count(*) FROM pg_roles WHERE rolname = 'cx'",
    );
}
