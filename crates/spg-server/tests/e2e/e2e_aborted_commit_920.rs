//! 9.2.0 — a COMMIT in an aborted transaction is a ROLLBACK, in the log
//! too.
//!
//! A failed statement is not logged; the COMMIT that follows it rolls the
//! transaction back, and it was logged as `COMMIT`. A restart replayed the
//! transaction without the failed statement and committed it: measured,
//! `BEGIN; INSERT 1; INSERT 1 (duplicate); COMMIT` left 0 rows live and 1
//! after a restart. PostgreSQL 18 leaves 0 either way.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn unique_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = common::tmp_base().join(format!("spg-aborted-commit-920-{tag}-{nanos}"));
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

fn frame(out: &mut Vec<u8>, ty: u8, body: &[u8]) {
    out.push(ty);
    out.extend_from_slice(&((body.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(body);
}

fn connect(addr: &str) -> TcpStream {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let mut body = 196_608u32.to_be_bytes().to_vec();
    body.extend_from_slice(b"user\0bench\0\0");
    let mut out = ((body.len() + 4) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
    while msg(&mut s).0 != b'Z' {}
    s
}

/// Simple query: the first column's values, errors ignored.
fn q(s: &mut TcpStream, sql: &str) -> Vec<String> {
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    let mut out = Vec::new();
    frame(&mut out, b'Q', &b);
    s.write_all(&out).unwrap();
    let mut rows = Vec::new();
    loop {
        let (ty, body) = msg(s);
        match ty {
            b'D' => {
                let len = i32::from_be_bytes([body[2], body[3], body[4], body[5]]) as usize;
                rows.push(String::from_utf8_lossy(&body[6..6 + len]).into_owned());
            }
            b'Z' => return rows,
            _ => {}
        }
    }
}

/// Extended protocol: Parse / Bind / Execute / Sync of `sql`.
fn ext(s: &mut TcpStream, sql: &str) {
    let mut p = vec![0u8];
    p.extend_from_slice(sql.as_bytes());
    p.extend_from_slice(&[0, 0, 0]);
    let mut out = Vec::new();
    frame(&mut out, b'P', &p);
    frame(&mut out, b'B', &[0, 0, 0, 0, 0, 0, 0]);
    frame(&mut out, b'E', &[0, 0, 0, 0, 0]);
    frame(&mut out, b'S', &[]);
    s.write_all(&out).unwrap();
    while msg(s).0 != b'Z' {}
}

fn spawn(dir: &Path) -> (common::ChildGuard, TcpStream) {
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .spawn();
    let s = connect(addrs.pgwire.as_ref().expect("pgwire"));
    (common::ChildGuard(raw), s)
}

fn restart_count(dir: &Path) -> Vec<String> {
    let (_g, mut s) = spawn(dir);
    q(&mut s, "SELECT count(*) FROM t")
}

#[test]
fn a_commit_after_a_failed_statement_stays_rolled_back_after_a_restart() {
    let dir = unique_dir("simple");
    {
        let (_g, mut s) = spawn(&dir);
        q(&mut s, "CREATE TABLE t (id int PRIMARY KEY)");
        q(&mut s, "BEGIN");
        q(&mut s, "INSERT INTO t VALUES (1)");
        q(&mut s, "INSERT INTO t VALUES (1)");
        q(&mut s, "COMMIT");
        assert_eq!(q(&mut s, "SELECT count(*) FROM t"), ["0"]);
    }
    assert_eq!(restart_count(&dir), ["0"], "the replay committed it");
}

#[test]
fn an_extended_protocol_commit_after_a_failure_stays_rolled_back() {
    let dir = unique_dir("extended");
    {
        let (_g, mut s) = spawn(&dir);
        q(&mut s, "CREATE TABLE t (id int PRIMARY KEY)");
        ext(&mut s, "BEGIN");
        ext(&mut s, "INSERT INTO t VALUES (1)");
        ext(&mut s, "INSERT INTO t VALUES (1)");
        ext(&mut s, "COMMIT");
        assert_eq!(q(&mut s, "SELECT count(*) FROM t"), ["0"]);
    }
    assert_eq!(restart_count(&dir), ["0"], "the replay committed it");
}

/// A lock timeout fails the statement; the engine only saw the statement
/// sent back to wait, so it did not know. PostgreSQL 18.6 aborts the
/// transaction and the COMMIT rolls back; SPG committed the row inserted
/// before the timeout.
#[test]
fn a_commit_after_a_lock_timeout_rolls_back() {
    let dir = unique_dir("locktimeout");
    {
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .arg("-")
            .arg_path(&dir.join("d.wal"))
            .with_pgwire()
            .spawn();
        let _g = common::ChildGuard(raw);
        let addr = addrs.pgwire.expect("pgwire");
        let mut a = connect(&addr);
        let mut b = connect(&addr);
        q(&mut a, "CREATE TABLE t (id int PRIMARY KEY, v int)");
        q(&mut a, "INSERT INTO t VALUES (1, 0)");
        q(&mut a, "BEGIN");
        q(&mut a, "UPDATE t SET v = 1 WHERE id = 1");
        q(&mut b, "SET lock_timeout = 200");
        q(&mut b, "BEGIN");
        q(&mut b, "INSERT INTO t VALUES (2, 0)");
        q(&mut b, "UPDATE t SET v = 2 WHERE id = 1");
        q(&mut b, "COMMIT");
        q(&mut a, "COMMIT");
        assert_eq!(q(&mut a, "SELECT id FROM t ORDER BY id"), ["1"]);
    }
    let (_g, mut s) = spawn(&dir);
    assert_eq!(
        q(&mut s, "SELECT id FROM t ORDER BY id"),
        ["1"],
        "after a restart"
    );
}
