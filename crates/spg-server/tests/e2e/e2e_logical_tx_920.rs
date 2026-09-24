//! 9.2.0 — a subscriber receives what its publisher COMMITTED, in the
//! session it was written in.
//!
//! The publisher forwarded a record when it could name the table it
//! writes, so BEGIN / COMMIT / ROLLBACK — which name none — were filtered
//! out, and the statements between them arrived at the subscriber as
//! autocommit writes: a transaction the publisher rolled back was applied
//! there anyway (measured once the subscription streamed: `1 2 3 99`
//! where the publisher held `2 3 99`). SET was filtered out the same way,
//! so a write that relied on its session's search path ran in the
//! subscriber's.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const READ_TIMEOUT: Duration = Duration::from_secs(60);

fn unique_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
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

struct Pair {
    _p: common::ChildGuard,
    _s: common::ChildGuard,
    publisher: TcpStream,
    subscriber: TcpStream,
}

/// A publisher (publication `pb` for `tables`, created on both sides by
/// `ddl`) and a subscriber streaming it.
fn pair(tag: &str, ddl: &[&str], tables: &str) -> Pair {
    let dir = unique_dir(tag);
    let (p_raw, p_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("p.db"))
        .arg("-")
        .arg_path(&dir.join("p.wal"))
        .with_repl()
        .with_logical_wal()
        .with_pgwire()
        .spawn();
    let p_guard = common::ChildGuard(p_raw);
    let (s_raw, s_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("s.db"))
        .arg("-")
        .arg_path(&dir.join("s.wal"))
        .with_pgwire()
        .spawn();
    let s_guard = common::ChildGuard(s_raw);
    let mut p = connect(&p_addrs.pgwire.expect("publisher pgwire"), &[]);
    let mut s = connect(&s_addrs.pgwire.expect("subscriber pgwire"), &[]);
    for sql in ddl {
        ok(&mut p, sql);
        ok(&mut s, sql);
    }
    ok(&mut p, &format!("CREATE PUBLICATION pb FOR TABLE {tables}"));
    let repl = p_addrs.repl.expect("repl");
    let (host, port) = repl.split_once(':').expect("host:port");
    ok(
        &mut s,
        &format!("CREATE SUBSCRIPTION sb CONNECTION 'host={host} port={port}' PUBLICATION pb"),
    );
    std::thread::sleep(Duration::from_millis(500));
    Pair {
        _p: p_guard,
        _s: s_guard,
        publisher: p,
        subscriber: s,
    }
}

/// What the subscriber answers to `listing` once it holds `marker`.
fn converged(s: &mut TcpStream, listing: &str, marker: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = String::new();
    while Instant::now() < deadline {
        seen = ids(s, listing);
        if seen.contains(marker) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    seen
}

#[test]
fn a_subscriber_receives_only_committed_transactions() {
    let mut x = pair("committed", &["CREATE TABLE t (id INT)"], "t");
    let p = &mut x.publisher;
    ok(p, "BEGIN");
    ok(p, "INSERT INTO t VALUES (1)");
    ok(p, "ROLLBACK");
    ok(p, "INSERT INTO t VALUES (2)");
    ok(p, "BEGIN");
    ok(p, "INSERT INTO t VALUES (3)");
    ok(p, "COMMIT");
    ok(p, "INSERT INTO t VALUES (99)");
    let listing = "SELECT id FROM t ORDER BY id";
    assert_eq!(ids(p, listing), "2 3 99");
    assert_eq!(
        converged(&mut x.subscriber, listing, "99"),
        "2 3 99",
        "the subscriber holds what the publisher committed"
    );
}

#[test]
fn a_subscriber_applies_writes_in_their_sessions_search_path() {
    let ddl = [
        "CREATE SCHEMA s1",
        "CREATE TABLE public.t (id INT)",
        "CREATE TABLE s1.t (id INT)",
    ];
    let mut x = pair("path", &ddl, "public.t, s1.t");
    let p = &mut x.publisher;
    ok(p, "SET search_path = s1");
    ok(p, "INSERT INTO t VALUES (1)");
    ok(p, "SET search_path = public");
    ok(p, "INSERT INTO t VALUES (99)");
    let listing =
        "SELECT 's1' || id FROM s1.t UNION ALL SELECT 'public' || id FROM public.t ORDER BY 1";
    assert_eq!(ids(p, listing), "public99 s11");
    assert_eq!(converged(&mut x.subscriber, listing, "99"), "public99 s11");
}
