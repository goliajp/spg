//! 9.2.0 — a follower applies every record its primary writes, in the
//! session and transaction it was written in.
//!
//! The follower had its own loop over the streamed WAL. It accepted two
//! record kinds — plain SQL and the 9.0.4 volatile inputs — and refused
//! everything else: a compressed statement (`SPG_WAL_COMPRESSION=lzss`,
//! 256 bytes and up), a MySQL session's write (always its own record
//! kind), an async commit's durability marker. And it applied every
//! statement on one session, so it had the interleaving defects recovery
//! had: measured on the parent, one connection's ROLLBACK undid another's
//! committed row on the follower (`10 99` where the primary held
//! `1 10 99`). It now goes through recovery's dispatcher.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const READ_TIMEOUT: Duration = Duration::from_secs(60);

fn unique_dir(tag: &str) -> PathBuf {
    let nanos = crate::common::unique_nanos();
    let p = common::tmp_base().join(format!("spg-follower-920-{tag}-{nanos}"));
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
fn a_follower_applies_long_statements_and_interleaved_transactions() {
    let dir = unique_dir("apply");
    let (p_raw, p_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("p.db"))
        .arg("-")
        .arg_path(&dir.join("p.wal"))
        .env("SPG_WAL_COMPRESSION", "lzss")
        .with_repl()
        .with_pgwire()
        .spawn();
    let _p = common::ChildGuard(p_raw);
    let (f_raw, f_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("f.db"))
        .arg("-")
        .arg_path(&dir.join("f.wal"))
        .env(
            "SPG_FOLLOW_OF",
            p_addrs.repl.as_ref().expect("repl").as_str(),
        )
        .with_pgwire()
        .spawn();
    let _f = common::ChildGuard(f_raw);
    let p_addr = p_addrs.pgwire.expect("primary pgwire");
    let mut a = connect(&p_addr, &[]);
    let mut b = connect(&p_addr, &[]);
    ok(&mut a, "CREATE TABLE t (id INT, pad TEXT)");
    let long = format!("INSERT INTO t VALUES (10, '{}')", "x".repeat(400));
    ok(&mut a, &long);
    ok(&mut a, "BEGIN");
    ok(&mut a, "INSERT INTO t VALUES (1, 'a')");
    ok(&mut b, "BEGIN");
    ok(&mut b, "INSERT INTO t VALUES (2, 'b')");
    ok(&mut b, "ROLLBACK");
    ok(&mut a, "COMMIT");
    ok(&mut a, "INSERT INTO t VALUES (99, 'last')");
    let listing = "SELECT id FROM t ORDER BY id";
    let expected = ids(&mut a, listing);
    assert_eq!(expected, "1 10 99");
    let mut f = connect(&f_addrs.pgwire.expect("follower pgwire"), &[]);
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = String::new();
    while Instant::now() < deadline {
        seen = query(&mut f, listing)
            .map(|r| r.join(" "))
            .unwrap_or_default();
        if seen.contains("99") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        seen, expected,
        "the follower holds what the primary committed"
    );
}

/// A follower restarted while its primary is in the middle of a
/// transaction keeps the half it already applied. Its recovery used to
/// roll that half back; streaming then resumed with the rest, and the
/// transaction's COMMIT committed only what arrived after the restart.
#[test]
fn a_follower_restarted_mid_transaction_keeps_the_first_half() {
    let dir = unique_dir("restart");
    let (p_raw, p_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("p.db"))
        .arg("-")
        .arg_path(&dir.join("p.wal"))
        .with_repl()
        .with_pgwire()
        .spawn();
    let _p = common::ChildGuard(p_raw);
    let repl = p_addrs.repl.clone().expect("repl");
    let follower = || {
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("f.db"))
            .arg("-")
            .arg_path(&dir.join("f.wal"))
            .env("SPG_FOLLOW_OF", repl.as_str())
            .with_pgwire()
            .spawn();
        (
            common::ChildGuard(raw),
            addrs.pgwire.expect("follower pgwire"),
        )
    };
    // Caught up = the follower has applied through the end of the
    // primary's WAL, by the primary offset it records after each batch.
    // Its own WAL starts wherever its first handshake did — a follower
    // that connects after the first write gets a snapshot and the rest
    // from there — so the two files' lengths are not comparable.
    let caught_up = || {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let p = common::wal_log_bytes(&dir.join("p.wal")).len() as u64;
            let f = std::fs::read(dir.join("f.wal.applied_pos"))
                .ok()
                .and_then(|b| b.try_into().ok())
                .map_or(0, u64::from_le_bytes);
            if p > 0 && f >= p {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "follower applied through {f} of {p} primary WAL bytes"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let (f_guard, _) = follower();
    let mut a = connect(&p_addrs.pgwire.expect("primary pgwire"), &[]);
    ok(&mut a, "CREATE TABLE t (id INT)");
    ok(&mut a, "BEGIN");
    ok(&mut a, "INSERT INTO t VALUES (1)");
    caught_up();
    let mut f_guard = f_guard;
    let _ = f_guard.0.kill(); // SIGKILL
    let _ = f_guard.0.wait();
    let (_f, f_addr) = follower();
    ok(&mut a, "INSERT INTO t VALUES (2)");
    ok(&mut a, "COMMIT");
    ok(&mut a, "INSERT INTO t VALUES (99)");
    let listing = "SELECT id FROM t ORDER BY id";
    assert_eq!(ids(&mut a, listing), "1 2 99");
    let mut f = connect(&f_addr, &[]);
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = String::new();
    while Instant::now() < deadline {
        seen = query(&mut f, listing)
            .map(|r| r.join(" "))
            .unwrap_or_default();
        if seen.contains("99") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(seen, "1 2 99", "the follower holds the whole transaction");
}

/// The rows the primary's freezer moves to the cold tier, and a TRUNCATE
/// that takes them out of it, reach the follower as the primary has them.
#[test]
fn a_follower_follows_a_freeze_and_a_truncate_of_cold_rows() {
    let dir = unique_dir("cold");
    let (p_raw, p_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("p.db"))
        .arg("-")
        .arg_path(&dir.join("p.wal"))
        .env("SPG_HOT_TIER_BYTES", "32")
        .env("SPG_FREEZER_TICK_MS", "50")
        .env("SPG_FREEZER_BATCH_ROWS", "3")
        .with_repl()
        .with_pgwire()
        .spawn();
    let _p = common::ChildGuard(p_raw);
    let (f_raw, f_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("f.db"))
        .arg("-")
        .arg_path(&dir.join("f.wal"))
        .env(
            "SPG_FOLLOW_OF",
            p_addrs.repl.as_ref().expect("repl").as_str(),
        )
        .with_pgwire()
        .spawn();
    let _f = common::ChildGuard(f_raw);
    let mut a = connect(&p_addrs.pgwire.expect("primary pgwire"), &[]);
    let mut f = connect(&f_addrs.pgwire.expect("follower pgwire"), &[]);
    ok(&mut a, "CREATE TABLE t (id INT PRIMARY KEY, pad TEXT)");
    ok(&mut a, "CREATE TABLE u (id INT)");
    for i in 1..=12 {
        ok(&mut a, &format!("INSERT INTO t VALUES ({i}, 'row-{i}')"));
    }
    let deadline = Instant::now() + Duration::from_secs(15);
    while query(&mut a, "SELECT * FROM spg_stat_segment").map_or(0, |r| r.len()) < 2 {
        assert!(Instant::now() < deadline, "the freezer froze nothing");
        std::thread::sleep(Duration::from_millis(50));
    }
    let listing = "SELECT string_agg(id::text, ' ' ORDER BY id) FROM t";
    let follows = |f: &mut TcpStream, mark: i32, want: &str| {
        let deadline = Instant::now() + Duration::from_secs(10);
        let marked = format!("SELECT count(*) FROM u WHERE id = {mark}");
        while ids(f, &marked) != "1" {
            assert!(
                Instant::now() < deadline,
                "the follower did not apply {mark}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(ids(f, listing), want);
    };
    let all = (1..=12)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(ids(&mut a, listing), all);
    ok(&mut a, "INSERT INTO u VALUES (1)");
    follows(&mut f, 1, &all);
    ok(&mut a, "TRUNCATE t");
    ok(&mut a, "INSERT INTO t VALUES (99, 'last')");
    assert_eq!(ids(&mut a, listing), "99");
    ok(&mut a, "INSERT INTO u VALUES (2)");
    follows(&mut f, 2, "99");
}
