//! 9.2.0 — a subscription made over the PostgreSQL wire streams.
//!
//! CREATE / ALTER / DROP SUBSCRIPTION start and stop a worker, and only
//! the native protocol ever reconciled the workers after one: over
//! pgwire (and MySQL's wire) the subscription was recorded, answered
//! `CREATE SUBSCRIPTION`, and nothing streamed until the server
//! restarted. Measured on the parent: nothing arrived in ten seconds.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const READ_TIMEOUT: Duration = Duration::from_secs(60);

fn unique_dir(tag: &str) -> PathBuf {
    let nanos = crate::common::unique_nanos();
    let p = common::tmp_base().join(format!("spg-logical-920-{tag}-{nanos}"));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn pg_msg(s: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut header = [0u8; 5];
    s.read_exact(&mut header).expect("pg header");
    let ty = header[0];
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    let mut body = vec![0u8; len.saturating_sub(4)];
    if !body.is_empty() {
        s.read_exact(&mut body).expect("pg body");
    }
    (ty, body)
}

/// Connect with extra startup parameters (name, value).
fn connect(addr: &str, params: &[(&str, &str)]) -> TcpStream {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    let mut body = Vec::new();
    body.extend_from_slice(&196_608u32.to_be_bytes());
    body.extend_from_slice(b"user\0bench\0");
    for (k, v) in params {
        body.extend_from_slice(k.as_bytes());
        body.push(0);
        body.extend_from_slice(v.as_bytes());
        body.push(0);
    }
    body.push(0);
    let total = (body.len() + 4) as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
    loop {
        if pg_msg(&mut s).0 == b'Z' {
            break;
        }
    }
    s
}

/// Run `sql`; every value of the first column, or the error.
fn query(s: &mut TcpStream, sql: &str) -> Result<Vec<String>, String> {
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    let mut q: Vec<u8> = vec![b'Q'];
    q.extend_from_slice(&((b.len() + 4) as u32).to_be_bytes());
    q.extend_from_slice(&b);
    s.write_all(&q).unwrap();
    let mut rows = Vec::new();
    let mut err = None;
    loop {
        let (ty, body) = pg_msg(s);
        match ty {
            b'D' => {
                let len = i32::from_be_bytes([body[2], body[3], body[4], body[5]]);
                rows.push(if len < 0 {
                    String::from("NULL")
                } else {
                    String::from_utf8_lossy(&body[6..6 + len as usize]).into_owned()
                });
            }
            b'E' => err = Some(String::from_utf8_lossy(&body).into_owned()),
            b'Z' => break,
            _ => {}
        }
    }
    err.map_or(Ok(rows), Err)
}

fn ok(s: &mut TcpStream, sql: &str) {
    if let Err(e) = query(s, sql) {
        panic!("{sql}: {e}");
    }
}

fn ids(s: &mut TcpStream, sql: &str) -> String {
    query(s, sql)
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .join(" ")
}

#[test]
fn a_subscription_created_over_pgwire_streams() {
    let dir = unique_dir("committed");
    let (p_raw, p_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("p.db"))
        .arg("-")
        .arg_path(&dir.join("p.wal"))
        .with_repl()
        .with_logical_wal()
        .with_pgwire()
        .spawn();
    let _p = common::ChildGuard(p_raw);
    let (s_raw, s_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("s.db"))
        .arg("-")
        .arg_path(&dir.join("s.wal"))
        .with_pgwire()
        .spawn();
    let _s = common::ChildGuard(s_raw);
    let mut p = connect(&p_addrs.pgwire.expect("publisher pgwire"), &[]);
    let mut s = connect(&s_addrs.pgwire.expect("subscriber pgwire"), &[]);
    ok(&mut p, "CREATE TABLE t (id INT)");
    ok(&mut p, "CREATE PUBLICATION pb FOR TABLE t");
    ok(&mut s, "CREATE TABLE t (id INT)");
    let repl = p_addrs.repl.expect("repl");
    let (host, port) = repl.split_once(':').expect("host:port");
    ok(
        &mut s,
        &format!(
            "CREATE SUBSCRIPTION sb CONNECTION 'host={host} port={port}' PUBLICATION pb WITH (copy_data = false)"
        ),
    );
    std::thread::sleep(Duration::from_millis(500));
    ok(&mut p, "INSERT INTO t VALUES (2)");
    ok(&mut p, "INSERT INTO t VALUES (99)");
    let listing = "SELECT id FROM t ORDER BY id";
    assert_eq!(ids(&mut p, listing), "2 99");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = String::new();
    while Instant::now() < deadline {
        seen = ids(&mut s, listing);
        if seen.contains("99") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        seen, "2 99",
        "the subscriber streams what the publisher writes"
    );
}

/// Polls `sql` until it answers `want` or ten seconds pass.
fn eventually(s: &mut TcpStream, sql: &str, want: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = String::new();
    while Instant::now() < deadline {
        seen = ids(s, sql);
        if seen == want {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    seen
}

/// ALTER SUBSCRIPTION takes effect on the worker: DISABLE stops it, ENABLE
/// starts it where it left off, and SET PUBLICATION restarts it on the new
/// publications.
#[test]
fn alter_subscription_reaches_its_worker() {
    let dir = unique_dir("alter");
    let (p_raw, p_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("p.db"))
        .arg("-")
        .arg_path(&dir.join("p.wal"))
        .with_repl()
        .with_logical_wal()
        .with_pgwire()
        .spawn();
    let _p = common::ChildGuard(p_raw);
    let (s_raw, s_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("s.db"))
        .arg("-")
        .arg_path(&dir.join("s.wal"))
        .with_pgwire()
        .spawn();
    let _s = common::ChildGuard(s_raw);
    let mut p = connect(&p_addrs.pgwire.expect("publisher pgwire"), &[]);
    let mut s = connect(&s_addrs.pgwire.expect("subscriber pgwire"), &[]);
    for sql in [
        "CREATE TABLE t (id INT)",
        "CREATE TABLE u (id INT)",
        "CREATE PUBLICATION pt FOR TABLE t",
        "CREATE PUBLICATION pu FOR TABLE u",
    ] {
        ok(&mut p, sql);
    }
    ok(&mut s, "CREATE TABLE t (id INT)");
    ok(&mut s, "CREATE TABLE u (id INT)");
    let repl = p_addrs.repl.expect("repl");
    let (host, port) = repl.split_once(':').expect("host:port");
    ok(
        &mut s,
        &format!(
            "CREATE SUBSCRIPTION sb CONNECTION 'host={host} port={port}' PUBLICATION pt WITH (copy_data = false)"
        ),
    );
    std::thread::sleep(Duration::from_millis(500));
    let (t, u) = (
        "SELECT id FROM t ORDER BY id",
        "SELECT id FROM u ORDER BY id",
    );
    ok(&mut p, "INSERT INTO t VALUES (1)");
    assert_eq!(eventually(&mut s, t, "1"), "1");
    ok(&mut s, "ALTER SUBSCRIPTION sb DISABLE");
    ok(&mut p, "INSERT INTO t VALUES (2)");
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(
        ids(&mut s, t),
        "1",
        "a disabled subscription applies nothing"
    );
    ok(&mut s, "ALTER SUBSCRIPTION sb ENABLE");
    assert_eq!(eventually(&mut s, t, "1 2"), "1 2");
    ok(
        &mut s,
        "ALTER SUBSCRIPTION sb SET PUBLICATION pu WITH (copy_data = false)",
    );
    std::thread::sleep(Duration::from_millis(500));
    ok(&mut p, "INSERT INTO u VALUES (7)");
    ok(&mut p, "INSERT INTO t VALUES (3)");
    assert_eq!(eventually(&mut s, u, "7"), "7");
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(ids(&mut s, t), "1 2", "t is no longer published to it");
}
