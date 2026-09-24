//! 9.2.0 — each connection's statements run in its own session.
//!
//! One engine serves every connection. Until 9.2.0 it held one installed
//! session: a connection installed its own and executed under a later
//! lock acquisition, by which time another connection could have
//! installed theirs; the commit queue's leader ran every queued INSERT in
//! whichever session its own thread held. Measured on the published
//! 9.1.0 with two groups of clients on different search paths: 1,301 of
//! 1,922 extended-protocol INSERTs (the queue path) and 265 of 638
//! `INSERT … RETURNING` landed in the other group's schema, and
//! extended-protocol SELECTs counted the other schema's rows.
//!
//! Two connections race here, each on its own search path and tagging
//! its rows with its own id. The witness is where the rows end up and
//! what each connection reads back — both independent of timing.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(60);
const ROUNDS: usize = 150;

fn unique_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = common::tmp_base().join(format!("spg-session-thread-{tag}-{nanos}"));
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

fn pg_connect(addr: &str) -> TcpStream {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    let mut body = Vec::new();
    body.extend_from_slice(&196_608u32.to_be_bytes());
    body.extend_from_slice(b"user\0bench\0\0");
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

/// Run one statement over the simple query protocol; return its
/// command tag, or the error message.
fn simple(s: &mut TcpStream, sql: &str) -> Result<String, String> {
    let mut q: Vec<u8> = vec![b'Q'];
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    q.extend_from_slice(&((b.len() + 4) as u32).to_be_bytes());
    q.extend_from_slice(&b);
    s.write_all(&q).unwrap();
    let mut tag = String::new();
    let mut err = None;
    loop {
        let (ty, body) = pg_msg(s);
        match ty {
            b'C' => {
                let end = body.iter().position(|&c| c == 0).unwrap_or(body.len());
                tag = String::from_utf8_lossy(&body[..end]).into_owned();
            }
            b'E' => {
                let mut pos = 0;
                while pos < body.len() && body[pos] != 0 {
                    let t = body[pos];
                    pos += 1;
                    let end = body[pos..].iter().position(|&c| c == 0).unwrap() + pos;
                    if t == b'M' {
                        err = Some(String::from_utf8_lossy(&body[pos..end]).into_owned());
                    }
                    pos = end + 1;
                }
            }
            b'Z' => break,
            _ => {}
        }
    }
    err.map_or(Ok(tag), Err)
}

/// The extended protocol's Parse/Bind/Execute for one statement.
fn extended(s: &mut TcpStream, sql: &str) -> Result<String, String> {
    let mut out: Vec<u8> = Vec::new();
    let mut p: Vec<u8> = vec![0];
    p.extend_from_slice(sql.as_bytes());
    p.push(0);
    p.extend_from_slice(&0u16.to_be_bytes());
    out.push(b'P');
    out.extend_from_slice(&((p.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(&p);
    let b: Vec<u8> = vec![0, 0, 0, 0, 0, 0, 0, 0];
    out.push(b'B');
    out.extend_from_slice(&((b.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(&b);
    let mut e: Vec<u8> = vec![0];
    e.extend_from_slice(&0u32.to_be_bytes());
    out.push(b'E');
    out.extend_from_slice(&((e.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(&e);
    out.push(b'S');
    out.extend_from_slice(&4u32.to_be_bytes());
    s.write_all(&out).unwrap();
    let mut tag = String::new();
    let mut err = None;
    loop {
        let (ty, body) = pg_msg(s);
        match ty {
            b'C' => {
                let end = body.iter().position(|&c| c == 0).unwrap_or(body.len());
                tag = String::from_utf8_lossy(&body[..end]).into_owned();
            }
            b'E' => {
                let mut pos = 0;
                while pos < body.len() && body[pos] != 0 {
                    let t = body[pos];
                    pos += 1;
                    let end = body[pos..].iter().position(|&c| c == 0).unwrap() + pos;
                    if t == b'M' {
                        err = Some(String::from_utf8_lossy(&body[pos..end]).into_owned());
                    }
                    pos = end + 1;
                }
            }
            b'Z' => break,
            _ => {}
        }
    }
    err.map_or(Ok(tag), Err)
}

/// Extended-protocol SELECT of one value; its text.
fn extended_scalar(s: &mut TcpStream, sql: &str) -> String {
    let mut out: Vec<u8> = Vec::new();
    let mut p: Vec<u8> = vec![0];
    p.extend_from_slice(sql.as_bytes());
    p.push(0);
    p.extend_from_slice(&0u16.to_be_bytes());
    out.push(b'P');
    out.extend_from_slice(&((p.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(&p);
    let b: Vec<u8> = vec![0, 0, 0, 0, 0, 0, 0, 0];
    out.push(b'B');
    out.extend_from_slice(&((b.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(&b);
    let mut e: Vec<u8> = vec![0];
    e.extend_from_slice(&0u32.to_be_bytes());
    out.push(b'E');
    out.extend_from_slice(&((e.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(&e);
    out.push(b'S');
    out.extend_from_slice(&4u32.to_be_bytes());
    s.write_all(&out).unwrap();
    let mut value = None;
    loop {
        let (ty, body) = pg_msg(s);
        match ty {
            b'D' => {
                let len = i32::from_be_bytes([body[2], body[3], body[4], body[5]]) as usize;
                value = Some(String::from_utf8_lossy(&body[6..6 + len]).into_owned());
            }
            b'E' => panic!("{sql}: {}", String::from_utf8_lossy(&body)),
            b'Z' => break,
            _ => {}
        }
    }
    value.unwrap_or_else(|| panic!("{sql}: no row"))
}

/// One connection's run: its search path, its tag, and what it saw of the
/// other connection's tag through its own `t`.
fn race(addr: &str, path: &'static str, mine: u32, theirs: u32) -> usize {
    let mut s = pg_connect(addr);
    simple(&mut s, &format!("SET search_path = {path}")).expect("set path");
    let mut foreign_seen = 0;
    for _ in 0..ROUNDS {
        extended(&mut s, &format!("INSERT INTO t VALUES ({mine})")).expect("queued insert");
        simple(
            &mut s,
            &format!("INSERT INTO t VALUES ({mine}) RETURNING id"),
        )
        .expect("inline insert");
        let n: usize = extended_scalar(
            &mut s,
            &format!("SELECT count(*) FROM t WHERE id = {theirs}"),
        )
        .parse()
        .expect("a count");
        foreign_seen += n;
    }
    foreign_seen
}

#[test]
fn concurrent_connections_keep_to_their_own_search_paths() {
    let dir = unique_dir("paths");
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .env("SPG_WAL", dir.join("d.wal").to_string_lossy().into_owned())
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let addr = addrs.pgwire.clone().expect("pgwire");
    let mut setup = pg_connect(&addr);
    for sql in [
        "CREATE SCHEMA s1",
        "CREATE TABLE public.t (id INT)",
        "CREATE TABLE s1.t (id INT)",
    ] {
        simple(&mut setup, sql).expect("setup");
    }
    let (a_addr, b_addr) = (addr.clone(), addr.clone());
    let a = std::thread::spawn(move || race(&a_addr, "s1", 1, 2));
    let b = std::thread::spawn(move || race(&b_addr, "public", 2, 1));
    let (a_saw, b_saw) = (a.join().expect("A"), b.join().expect("B"));
    let per_conn = (2 * ROUNDS).to_string();
    assert_eq!(
        extended_scalar(&mut setup, "SELECT count(*) FROM s1.t WHERE id = 1"),
        per_conn
    );
    assert_eq!(
        extended_scalar(&mut setup, "SELECT count(*) FROM public.t WHERE id = 2"),
        per_conn
    );
    assert_eq!(
        extended_scalar(&mut setup, "SELECT count(*) FROM s1.t WHERE id = 2"),
        "0"
    );
    assert_eq!(
        extended_scalar(&mut setup, "SELECT count(*) FROM public.t WHERE id = 1"),
        "0"
    );
    assert_eq!(
        (a_saw, b_saw),
        (0, 0),
        "each connection read only its own schema's t"
    );
}

/// Connect, and return the backend pid the server announced.
fn pg_connect_pid(addr: &str) -> (TcpStream, u32) {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    let mut body = Vec::new();
    body.extend_from_slice(&196_608u32.to_be_bytes());
    body.extend_from_slice(b"user\0bench\0\0");
    let total = (body.len() + 4) as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
    let mut pid = None;
    loop {
        let (ty, body) = pg_msg(&mut s);
        if ty == b'K' {
            pid = Some(u32::from_be_bytes([body[0], body[1], body[2], body[3]]));
        }
        if ty == b'Z' {
            break;
        }
    }
    (s, pid.expect("BackendKeyData"))
}

/// Run `sql` and collect the notifications that arrive with its answer:
/// (sending pid, channel, payload).
fn notifications_with(s: &mut TcpStream, sql: &str) -> Vec<(u32, String, String)> {
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    let mut q: Vec<u8> = vec![b'Q'];
    q.extend_from_slice(&((b.len() + 4) as u32).to_be_bytes());
    q.extend_from_slice(&b);
    s.write_all(&q).unwrap();
    let mut got = Vec::new();
    loop {
        let (ty, body) = pg_msg(s);
        match ty {
            b'A' => {
                let pid = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
                let rest = &body[4..];
                let ch_end = rest.iter().position(|&c| c == 0).expect("channel");
                let pl = &rest[ch_end + 1..];
                let pl_end = pl.iter().position(|&c| c == 0).expect("payload");
                got.push((
                    pid,
                    String::from_utf8_lossy(&rest[..ch_end]).into_owned(),
                    String::from_utf8_lossy(&pl[..pl_end]).into_owned(),
                ));
            }
            b'E' => panic!("{sql}: {}", String::from_utf8_lossy(&body)),
            b'Z' => break,
            _ => {}
        }
    }
    got
}

/// PostgreSQL 18 delivers a notification only to the backends LISTENing
/// on its channel and names the backend that sent it. 9.1.0 delivered it
/// to every connection, each told it came from itself.
#[test]
fn a_notification_reaches_only_its_listeners_and_names_its_sender() {
    let dir = unique_dir("notify");
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let addr = addrs.pgwire.clone().expect("pgwire");
    let (mut listener, _) = pg_connect_pid(&addr);
    let (mut bystander, _) = pg_connect_pid(&addr);
    let (mut sender, sender_pid) = pg_connect_pid(&addr);
    assert!(notifications_with(&mut listener, "LISTEN a").is_empty());
    assert!(notifications_with(&mut bystander, "SELECT 2").is_empty());
    let own = notifications_with(&mut sender, "NOTIFY a, 'x'");
    assert!(own.is_empty(), "the sender does not listen on a: {own:?}");
    assert_eq!(
        notifications_with(&mut listener, "SELECT 1"),
        vec![(sender_pid, String::from("a"), String::from("x"))]
    );
    assert_eq!(notifications_with(&mut bystander, "SELECT 1"), vec![]);
}
