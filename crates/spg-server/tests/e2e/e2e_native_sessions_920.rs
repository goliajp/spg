//! 9.2.0 — a native-protocol connection is a connection of its own.
//!
//! The native protocol ran every connection in the engine's session 0 and
//! transaction slot 0. One connection's `SET search_path` sent another's
//! writes to that schema; and its records reached the WAL untagged, so
//! recovery ran every native connection's statements in one session and
//! one transaction: a write another connection made during this one's
//! transaction was taken back with it.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

use spg_wire::{Op, build_query, encode, parse_error_response};

fn unique_tmpdir(label: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = common::tmp_base().join(format!("spg-native-920-{label}-{nanos}"));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn native(addr: &str) -> TcpStream {
    let s = common::connect_to(addr);
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s
}

fn send_query(s: &mut TcpStream, sql: &str) {
    let q = build_query(sql);
    let mut out = Vec::new();
    encode(&q, &mut out).unwrap();
    s.write_all(&out).unwrap();
}

fn drain_until_cc(s: &mut TcpStream, sql: &str) {
    loop {
        let mut header = [0u8; spg_wire::FRAME_HEADER_LEN];
        s.read_exact(&mut header).unwrap();
        let len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let op = Op::from_byte(header[4]).unwrap();
        let mut body = vec![0u8; len];
        if len > 0 {
            s.read_exact(&mut body).unwrap();
        }
        match op {
            Op::CommandComplete => return,
            Op::ErrorResponse | Op::Error => {
                let f = spg_wire::Frame { op, payload: body };
                panic!(
                    "SQL failed: {sql:?} → {}",
                    parse_error_response(&f).unwrap_or("<undecodable>")
                );
            }
            _ => continue,
        }
    }
}

fn exec_native(s: &mut TcpStream, sql: &str) {
    send_query(s, sql);
    drain_until_cc(s, sql);
}

fn pg_msg(s: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut header = [0u8; 5];
    s.read_exact(&mut header).expect("pg header");
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    let mut body = vec![0u8; len.saturating_sub(4)];
    if !body.is_empty() {
        s.read_exact(&mut body).expect("pg body");
    }
    (header[0], body)
}

/// A pgwire session: startup, then each statement to ReadyForQuery.
fn pg_exec(addr: &str, statements: &[&str]) {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let mut body = Vec::new();
    body.extend_from_slice(&196_608u32.to_be_bytes());
    body.extend_from_slice(b"user\0bench\0\0");
    let mut out = ((body.len() + 4) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
    while pg_msg(&mut s).0 != b'Z' {}
    for sql in statements {
        let mut q = vec![b'Q'];
        q.extend_from_slice(&((sql.len() + 5) as u32).to_be_bytes());
        q.extend_from_slice(sql.as_bytes());
        q.push(0);
        s.write_all(&q).unwrap();
        loop {
            let (ty, body) = pg_msg(&mut s);
            assert_ne!(ty, b'E', "{sql}: {}", String::from_utf8_lossy(&body));
            if ty == b'Z' {
                break;
            }
        }
    }
}

/// A pgwire query's single value, or its error.
fn pg_value(addr: &str, sql: &str) -> Result<String, String> {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let mut body = Vec::new();
    body.extend_from_slice(&196_608u32.to_be_bytes());
    body.extend_from_slice(b"user\0bench\0\0");
    let mut out = ((body.len() + 4) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
    while pg_msg(&mut s).0 != b'Z' {}
    let mut q = vec![b'Q'];
    q.extend_from_slice(&((sql.len() + 5) as u32).to_be_bytes());
    q.extend_from_slice(sql.as_bytes());
    q.push(0);
    s.write_all(&q).unwrap();
    let mut value = Err(String::from("no row"));
    loop {
        let (ty, body) = pg_msg(&mut s);
        match ty {
            b'D' => {
                let len = i32::from_be_bytes([body[2], body[3], body[4], body[5]]);
                value = Ok(match usize::try_from(len) {
                    Ok(len) => String::from_utf8_lossy(&body[6..6 + len]).into_owned(),
                    Err(_) => String::from("NULL"),
                });
            }
            b'E' => value = Err(String::from_utf8_lossy(&body).into_owned()),
            b'Z' => return value,
            _ => {}
        }
    }
}

#[test]
fn a_native_connections_search_path_is_its_own() {
    let dir = unique_tmpdir("path");
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .arg("-")
        .arg_path(&dir.join("wal.log"))
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let pg = addrs.pgwire.clone().expect("pgwire");
    pg_exec(
        &pg,
        &[
            "CREATE SCHEMA s1",
            "CREATE TABLE public.t (id INT)",
            "CREATE TABLE s1.t (id INT)",
        ],
    );
    let mut n1 = native(&addrs.native);
    let mut n2 = native(&addrs.native);
    exec_native(&mut n1, "SET search_path = s1");
    exec_native(&mut n2, "INSERT INTO t VALUES (1)");
    assert_eq!(pg_value(&pg, "SELECT count(*) FROM public.t").unwrap(), "1");
    assert_eq!(pg_value(&pg, "SELECT count(*) FROM s1.t").unwrap(), "0");
}

#[test]
fn another_native_connections_write_survives_this_ones_rollback_and_a_crash() {
    let dir = unique_tmpdir("rollback");
    let spawn = || {
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("spg.db"))
            .arg("-")
            .arg_path(&dir.join("wal.log"))
            .with_pgwire()
            .spawn();
        (common::ChildGuard(raw), addrs)
    };
    let (guard, addrs) = spawn();
    pg_exec(
        &addrs.pgwire.clone().expect("pgwire"),
        &["CREATE TABLE t (id INT)"],
    );
    let mut n1 = native(&addrs.native);
    let mut n2 = native(&addrs.native);
    exec_native(&mut n1, "BEGIN");
    exec_native(&mut n1, "INSERT INTO t VALUES (1)");
    exec_native(&mut n2, "INSERT INTO t VALUES (2)");
    exec_native(&mut n1, "ROLLBACK");
    let listing = "SELECT string_agg(id::text, ' ' ORDER BY id) FROM t";
    assert_eq!(
        pg_value(&addrs.pgwire.clone().unwrap(), listing).unwrap(),
        "2"
    );
    let mut guard = guard;
    let _ = guard.0.kill(); // SIGKILL
    let _ = guard.0.wait();
    let (_guard, addrs) = spawn();
    assert_eq!(pg_value(&addrs.pgwire.unwrap(), listing).unwrap(), "2");
}
