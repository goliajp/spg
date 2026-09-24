//! 9.2.0 — concurrent COMMITs share fsyncs.
//!
//! An explicit transaction's COMMIT fsynced the WAL while holding the WAL
//! mutex, so concurrent commits took their fsyncs one at a time and
//! throughput stayed flat however many clients committed. The record is
//! now written under the engine lock and made durable after it, by one
//! fsync covering every record written so far.
//!
//! Counted, not timed: the fsyncs the server reports against the COMMITs
//! it acknowledged. The test directory is tmpfs, where an fsync costs
//! nothing and commits would never meet one in flight, so each fsync is
//! given a disk's latency (`SPG_CHAOS_FSYNC_DELAY_US`).

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(60);
const CLIENTS: usize = 8;
const TXNS: usize = 25;

fn unique_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = common::tmp_base().join(format!("spg-group-commit-{tag}-{nanos}"));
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

fn fsyncs(trace: &std::path::Path) -> usize {
    std::fs::read_to_string(trace)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.contains("client_fsync"))
        .count()
}

#[test]
fn concurrent_commits_share_their_fsyncs() {
    let dir = unique_dir("share");
    let trace = dir.join("wal-trace.log");
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        // Long enough that every other client's COMMIT arrives while an
        // fsync is running, however busy the machine: at 3 ms a loaded
        // host spread the arrivals out (101 fsyncs where an idle one
        // took 50) and the verdict depended on the scheduler.
        .env("SPG_CHAOS_FSYNC_DELAY_US", "20000")
        .env("SPG_WAL_TRACE", trace.to_string_lossy().into_owned())
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let addr = addrs.pgwire.expect("pgwire");
    let mut setup = connect(&addr, &[]);
    ok(&mut setup, "CREATE TABLE t (id INT)");
    let before = fsyncs(&trace);
    let workers: Vec<_> = (0..CLIENTS)
        .map(|c| {
            let addr = addr.clone();
            std::thread::spawn(move || {
                let mut s = connect(&addr, &[]);
                for i in 0..TXNS {
                    ok(&mut s, "BEGIN");
                    ok(&mut s, &format!("INSERT INTO t VALUES ({})", c * TXNS + i));
                    ok(&mut s, "COMMIT");
                }
            })
        })
        .collect();
    for w in workers {
        w.join().expect("client");
    }
    let commits = CLIENTS * TXNS;
    assert_eq!(
        ids(&mut setup, "SELECT count(*) FROM t"),
        commits.to_string()
    );
    let used = fsyncs(&trace) - before;
    eprintln!("group commit: {used} fsyncs for {commits} COMMITs");
    assert!(
        used > 0,
        "the trace saw no fsync at all — the instrument is not reading"
    );
    assert!(
        used * 2 < commits,
        "{used} fsyncs for {commits} concurrent COMMITs: they are not being shared"
    );
}

/// A COMMIT whose fsync fails cannot be taken back in memory — other
/// connections may already have built on it — so the WAL refuses every
/// later write until a restart, and the restart comes up without it.
/// Before 9.2.0 the server cut the COMMIT's record and carried on: the
/// transaction's rows stayed visible until the next restart quietly
/// removed them.
#[test]
fn a_commit_whose_fsync_fails_stops_writes_until_restart() {
    let dir = unique_dir("poison");
    let spawn = |fail: bool| {
        let mut b = common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .arg("-")
            .arg_path(&dir.join("d.wal"))
            .with_pgwire();
        if fail {
            // fsync #1 = CREATE TABLE, #2 = the COMMIT.
            b = b.env("SPG_FAIL_FSYNC_AT", "2");
        }
        b.spawn()
    };
    let (raw, addrs) = spawn(true);
    let mut guard = common::ChildGuard(raw);
    let mut a = connect(&addrs.pgwire.expect("pgwire"), &[]);
    ok(&mut a, "CREATE TABLE t (id INT)");
    ok(&mut a, "BEGIN");
    ok(&mut a, "INSERT INTO t VALUES (1)");
    assert!(
        query(&mut a, "COMMIT").is_err(),
        "the failed fsync reaches the client"
    );
    let refused = query(&mut a, "INSERT INTO t VALUES (2)").expect_err("writes are refused");
    assert!(refused.contains("restart"), "{refused}");
    let _ = guard.0.kill(); // SIGKILL; restart is the way out
    let _ = guard.0.wait();
    let (raw, addrs) = spawn(false);
    let _guard = common::ChildGuard(raw);
    let mut c = connect(&addrs.pgwire.expect("pgwire"), &[]);
    assert_eq!(ids(&mut c, "SELECT count(*) FROM t"), "0");
    ok(&mut c, "INSERT INTO t VALUES (3)");
}
