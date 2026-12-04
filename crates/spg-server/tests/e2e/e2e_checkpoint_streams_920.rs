//! 9.2.0 — a CHECKPOINT on a primary or publisher does not lose what
//! its streams have not sent yet.
//!
//! A checkpoint writes a snapshot and cuts the WAL back to zero bytes.
//! A follower or subscriber streaming that WAL holds an offset into the
//! old file: it read nothing until the new file grew past that offset,
//! then read the new file from the middle of a record.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const READ_TIMEOUT: Duration = Duration::from_secs(60);

fn unique_dir(tag: &str) -> PathBuf {
    let nanos = crate::common::unique_nanos();
    let p = common::tmp_base().join(format!("spg-ckpt-streams-920-{tag}-{nanos}"));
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

fn spawn_primary(dir: &std::path::Path) -> (common::ChildGuard, common::ServerAddrs) {
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("p.db"))
        .arg("-")
        .arg_path(&dir.join("p.wal"))
        .with_repl()
        .with_logical_wal()
        .with_pgwire()
        .spawn();
    (common::ChildGuard(raw), addrs)
}

fn spawn_follower(dir: &std::path::Path, repl: &str) -> (common::ChildGuard, String) {
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("f.db"))
        .arg("-")
        .arg_path(&dir.join("f.wal"))
        .env("SPG_FOLLOW_OF", repl)
        .with_pgwire()
        .spawn();
    (
        common::ChildGuard(raw),
        addrs.pgwire.expect("follower pgwire"),
    )
}

/// What `s` answers to `listing` once it holds `marker` (or after 10 s).
fn converged(s: &mut TcpStream, listing: &str, marker: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = String::new();
    while Instant::now() < deadline {
        seen = query(s, listing).map(|r| r.join(" ")).unwrap_or_default();
        if seen.contains(marker) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    seen
}

/// Writes whose records make the WAL longer than what follows the
/// checkpoint, so a stream still reading at the old offset is past the
/// end of the new file.
fn before_checkpoint(p: &mut TcpStream) {
    ok(p, "CREATE TABLE t (id INT, pad TEXT)");
    for i in 1..=3 {
        ok(
            p,
            &format!("INSERT INTO t VALUES ({i}, '{}')", "x".repeat(300)),
        );
    }
}

const LISTING: &str = "SELECT id FROM t ORDER BY id";

#[test]
fn a_follower_keeps_streaming_across_a_primary_checkpoint() {
    let dir = unique_dir("follower");
    let (_p, p_addrs) = spawn_primary(&dir);
    let (_f, f_addr) = spawn_follower(&dir, p_addrs.repl.as_deref().expect("repl"));
    let mut p = connect(&p_addrs.pgwire.expect("primary pgwire"), &[]);
    before_checkpoint(&mut p);
    let mut f = connect(&f_addr, &[]);
    assert_eq!(converged(&mut f, LISTING, "3"), "1 2 3");
    ok(&mut p, "CHECKPOINT");
    ok(&mut p, "INSERT INTO t VALUES (4, 'y')");
    ok(&mut p, "INSERT INTO t VALUES (99, 'last')");
    assert_eq!(ids(&mut p, LISTING), "1 2 3 4 99");
    assert_eq!(converged(&mut f, LISTING, "99"), "1 2 3 4 99");
}

#[test]
fn a_follower_that_reconnects_after_a_primary_checkpoint_catches_up() {
    let dir = unique_dir("reconnect");
    let (_p, p_addrs) = spawn_primary(&dir);
    let repl = p_addrs.repl.clone().expect("repl");
    let (f_guard, f_addr) = spawn_follower(&dir, &repl);
    let mut p = connect(&p_addrs.pgwire.expect("primary pgwire"), &[]);
    before_checkpoint(&mut p);
    let mut f = connect(&f_addr, &[]);
    assert_eq!(converged(&mut f, LISTING, "3"), "1 2 3");
    drop(f);
    drop(f_guard);
    ok(&mut p, "CHECKPOINT");
    ok(&mut p, "INSERT INTO t VALUES (4, 'y')");
    ok(&mut p, "INSERT INTO t VALUES (99, 'last')");
    let (_f, f_addr) = spawn_follower(&dir, &repl);
    let mut f = connect(&f_addr, &[]);
    assert_eq!(converged(&mut f, LISTING, "99"), "1 2 3 4 99");
}

#[test]
fn a_subscriber_keeps_streaming_across_a_publisher_checkpoint() {
    let dir = unique_dir("subscriber");
    let (_p, p_addrs) = spawn_primary(&dir);
    let (s_raw, s_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("s.db"))
        .arg("-")
        .arg_path(&dir.join("s.wal"))
        .with_pgwire()
        .spawn();
    let _s = common::ChildGuard(s_raw);
    let mut p = connect(&p_addrs.pgwire.expect("publisher pgwire"), &[]);
    let mut s = connect(&s_addrs.pgwire.expect("subscriber pgwire"), &[]);
    ok(&mut s, "CREATE TABLE t (id INT, pad TEXT)");
    let repl = p_addrs.repl.expect("repl");
    let (host, port) = repl.split_once(':').expect("host:port");
    before_checkpoint(&mut p);
    ok(&mut p, "CREATE PUBLICATION pb FOR TABLE t");
    ok(
        &mut s,
        &format!(
            "CREATE SUBSCRIPTION sb CONNECTION 'host={host} port={port}' PUBLICATION pb WITH (copy_data = false)"
        ),
    );
    // Its worker has connected (a write before that is not streamed:
    // `e2e_logical_tx_920`).
    std::thread::sleep(Duration::from_millis(500));
    ok(&mut p, "INSERT INTO t VALUES (5, 'z')");
    assert_eq!(converged(&mut s, LISTING, "5"), "5");
    ok(&mut p, "CHECKPOINT");
    ok(&mut p, "INSERT INTO t VALUES (6, 'y')");
    ok(&mut p, "INSERT INTO t VALUES (99, 'last')");
    assert_eq!(converged(&mut s, LISTING, "99"), "5 6 99");
}

/// A follower that first connects while a transaction is open on the
/// primary receives the whole transaction. It was sent a snapshot of the
/// committed data and the log from the current end, so the half written
/// before it connected reached it in neither.
#[test]
fn a_follower_that_joins_mid_transaction_receives_all_of_it() {
    let dir = unique_dir("join");
    let (_p, p_addrs) = spawn_primary(&dir);
    let mut p = connect(&p_addrs.pgwire.expect("primary pgwire"), &[]);
    ok(&mut p, "CREATE TABLE t (id INT, pad TEXT)");
    ok(&mut p, "BEGIN");
    ok(&mut p, "INSERT INTO t VALUES (1, 'a')");
    let (_f, f_addr) = spawn_follower(&dir, p_addrs.repl.as_deref().expect("repl"));
    let mut f = connect(&f_addr, &[]);
    // The follower has bootstrapped once it knows the table.
    let deadline = Instant::now() + Duration::from_secs(10);
    while let Err(e) = query(&mut f, "SELECT count(*) FROM t") {
        assert!(
            Instant::now() < deadline,
            "follower never bootstrapped: {e}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    ok(&mut p, "INSERT INTO t VALUES (2, 'b')");
    ok(&mut p, "COMMIT");
    ok(&mut p, "INSERT INTO t VALUES (99, 'last')");
    assert_eq!(ids(&mut p, LISTING), "1 2 99");
    assert_eq!(converged(&mut f, LISTING, "99"), "1 2 99");
}

/// A follower that joins after a session changed its search path applies
/// that session's later writes in it.
#[test]
fn a_follower_that_joins_after_a_set_applies_writes_in_that_path() {
    let dir = unique_dir("join-path");
    let (_p, p_addrs) = spawn_primary(&dir);
    let mut p = connect(&p_addrs.pgwire.expect("primary pgwire"), &[]);
    ok(&mut p, "CREATE SCHEMA s1");
    ok(&mut p, "CREATE TABLE public.t (id INT)");
    ok(&mut p, "CREATE TABLE s1.t (id INT)");
    ok(&mut p, "SET search_path = s1");
    ok(&mut p, "INSERT INTO t VALUES (1)");
    let (_f, f_addr) = spawn_follower(&dir, p_addrs.repl.as_deref().expect("repl"));
    let mut f = connect(&f_addr, &[]);
    let listing =
        "SELECT 's1' || id FROM s1.t UNION ALL SELECT 'public' || id FROM public.t ORDER BY 1";
    assert_eq!(converged(&mut f, listing, "s11"), "s11");
    ok(&mut p, "INSERT INTO t VALUES (99)");
    assert_eq!(ids(&mut p, listing), "s11 s199");
    assert_eq!(converged(&mut f, listing, "99"), "s11 s199");
}

/// A subscriber that restarts across its publisher's checkpoint resumes
/// where it stopped. It resumed at a byte offset of the old file, and
/// dropped every later unit until the new file grew past that offset.
#[test]
fn a_subscriber_restarted_across_a_publisher_checkpoint_resumes() {
    let dir = unique_dir("sub-restart");
    let (_p, p_addrs) = spawn_primary(&dir);
    let subscriber = || {
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("s.db"))
            .arg("-")
            .arg_path(&dir.join("s.wal"))
            .with_pgwire()
            .spawn();
        (
            common::ChildGuard(raw),
            addrs.pgwire.expect("subscriber pgwire"),
        )
    };
    let (s_guard, s_addr) = subscriber();
    let mut p = connect(&p_addrs.pgwire.expect("publisher pgwire"), &[]);
    let mut s = connect(&s_addr, &[]);
    ok(&mut s, "CREATE TABLE t (id INT, pad TEXT)");
    before_checkpoint(&mut p);
    ok(&mut p, "CREATE PUBLICATION pb FOR TABLE t");
    let repl = p_addrs.repl.expect("repl");
    let (host, port) = repl.split_once(':').expect("host:port");
    ok(
        &mut s,
        &format!(
            "CREATE SUBSCRIPTION sb CONNECTION 'host={host} port={port}' PUBLICATION pb WITH (copy_data = false)"
        ),
    );
    std::thread::sleep(Duration::from_millis(500));
    for i in 5..=8 {
        ok(
            &mut p,
            &format!("INSERT INTO t VALUES ({i}, '{}')", "x".repeat(300)),
        );
    }
    assert_eq!(converged(&mut s, LISTING, "8"), "5 6 7 8");
    drop(s);
    drop(s_guard);
    ok(&mut p, "CHECKPOINT");
    ok(&mut p, "INSERT INTO t VALUES (9, 'y')");
    ok(&mut p, "INSERT INTO t VALUES (99, 'last')");
    let (_s, s_addr) = subscriber();
    let mut s = connect(&s_addr, &[]);
    assert_eq!(converged(&mut s, LISTING, "99"), "5 6 7 8 9 99");
}

/// A follower that bootstrapped from a snapshot keeps what its server set
/// up on its engine. The snapshot replaced the engine with a new one that
/// had only a clock: pg_stat_activity, pg_backend_pid(), the spill storage
/// and the rest of what the server installs at boot were gone.
#[test]
fn a_bootstrapped_follower_keeps_its_engine_set_up() {
    let dir = unique_dir("setup");
    let (_p, p_addrs) = spawn_primary(&dir);
    let mut p = connect(&p_addrs.pgwire.expect("primary pgwire"), &[]);
    ok(&mut p, "CREATE TABLE t (id INT)");
    let (_f, f_addr) = spawn_follower(&dir, p_addrs.repl.as_deref().expect("repl"));
    let mut f = connect(&f_addr, &[]);
    let deadline = Instant::now() + Duration::from_secs(10);
    while let Err(e) = query(&mut f, "SELECT count(*) FROM t") {
        assert!(
            Instant::now() < deadline,
            "follower never bootstrapped: {e}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // pg_stat_activity is filled by a callback the server installs; the
    // querying connection is one of its rows.
    assert_eq!(
        ids(
            &mut f,
            "SELECT count(*) FROM pg_stat_activity WHERE pid = pg_backend_pid()"
        ),
        "1"
    );
}
