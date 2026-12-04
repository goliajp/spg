//! 9.2.0 — MySQL's `LOCK TABLES` takes real locks.
//!
//! Measured on MySQL 9.7.4: while connection A holds `LOCK TABLES t WRITE`,
//! connection B's INSERT (and SELECT) into `t` waits until A unlocks; with
//! `READ`, B reads at once and its write waits. The locks end at `UNLOCK
//! TABLES`, `START TRANSACTION` or A's disconnect; B gives up after
//! `lock_wait_timeout` with 1205. A itself may use only the tables it
//! locked (1100) and not write one it locked READ (1099). SPG accepted the
//! statement and locked nothing: B's INSERT went through at once.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub(crate) fn unique_dir(tag: &str) -> PathBuf {
    let nanos = crate::common::unique_nanos();
    let p = common::tmp_base().join(format!("spg-mysql-lock-tables-{tag}-{nanos}"));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn read_packet(s: &mut TcpStream) -> Vec<u8> {
    let mut hdr = [0u8; 4];
    s.read_exact(&mut hdr).expect("read header");
    let len = u32::from(hdr[0]) | (u32::from(hdr[1]) << 8) | (u32::from(hdr[2]) << 16);
    let mut payload = vec![0u8; len as usize];
    s.read_exact(&mut payload).expect("read payload");
    payload
}

fn write_packet(s: &mut TcpStream, seqno: u8, payload: &[u8]) {
    let len = payload.len() as u32;
    s.write_all(&[len as u8, (len >> 8) as u8, (len >> 16) as u8, seqno])
        .unwrap();
    s.write_all(payload).unwrap();
}

/// A connection whose reads give up after 20 s, so a statement that never
/// returns fails the test instead of hanging it.
pub(crate) fn connect(addr: &str) -> TcpStream {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let _greeting = read_packet(&mut s);
    let caps: u32 = 0x0000_0200 | 0x0000_8000 | 0x0008_0000;
    let mut p = caps.to_le_bytes().to_vec();
    p.extend_from_slice(&16_777_215u32.to_le_bytes());
    p.push(0xff);
    p.extend_from_slice(&[0u8; 23]);
    p.extend_from_slice(b"anyone\0\0mysql_native_password\0");
    write_packet(&mut s, 1, &p);
    assert_eq!(read_packet(&mut s)[0], 0x00, "auth");
    s
}

/// Run `sql`: `Ok(rows of the first column)` or `Err(errno)`.
pub(crate) fn run(s: &mut TcpStream, sql: &str) -> Result<Vec<String>, u16> {
    let mut p = vec![0x03];
    p.extend_from_slice(sql.as_bytes());
    write_packet(s, 0, &p);
    let first = read_packet(s);
    match first[0] {
        0x00 => return Ok(Vec::new()),
        0xff => return Err(u16::from_le_bytes([first[1], first[2]])),
        _ => {}
    }
    for _ in 0..first[0] {
        read_packet(s);
    }
    assert_eq!(read_packet(s)[0], 0xfe, "EOF after the column definitions");
    let mut rows = Vec::new();
    loop {
        let pkt = read_packet(s);
        if pkt[0] == 0xfe && pkt.len() < 9 {
            return Ok(rows);
        }
        let n = usize::from(pkt[0]);
        rows.push(String::from_utf8_lossy(&pkt[1..=n]).into_owned());
    }
}

pub(crate) fn ok(s: &mut TcpStream, sql: &str) -> Vec<String> {
    run(s, sql).unwrap_or_else(|e| panic!("{sql}: errno {e}"))
}

pub(crate) type Answer = (Result<Vec<String>, u16>, Duration);

/// Run `sql` on `s` in a thread; its answer and how long it took arrive on
/// the channel.
pub(crate) fn in_background(mut s: TcpStream, sql: &'static str) -> mpsc::Receiver<Answer> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let t0 = Instant::now();
        let r = run(&mut s, sql);
        tx.send((r, t0.elapsed())).unwrap();
    });
    rx
}

pub(crate) fn still_waiting(rx: &mpsc::Receiver<Answer>, what: &str) {
    if let Ok(answer) = rx.recv_timeout(Duration::from_millis(1200)) {
        panic!("{what} should wait for the lock, but returned {answer:?}");
    }
}

pub(crate) fn answer(rx: &mpsc::Receiver<Answer>) -> Answer {
    rx.recv_timeout(Duration::from_secs(15))
        .expect("the waiting statement returns once the lock is gone")
}

pub(crate) fn spawn(dir: &std::path::Path) -> (common::ChildGuard, String) {
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_mysqlwire()
        .spawn();
    (
        common::ChildGuard(raw),
        addrs.mysqlwire.expect("mysql-wire"),
    )
}

#[test]
fn a_write_lock_holds_back_another_sessions_insert_until_unlock() {
    let dir = unique_dir("write");
    let (_g, addr) = spawn(&dir);
    let mut a = connect(&addr);
    ok(&mut a, "CREATE TABLE lk (a INT)");
    ok(&mut a, "CREATE TABLE other (a INT)");
    ok(&mut a, "LOCK TABLES lk WRITE");
    let b = in_background(connect(&addr), "INSERT INTO lk VALUES (1)");
    still_waiting(&b, "B's INSERT");
    let c = in_background(connect(&addr), "SELECT count(*) FROM lk");
    still_waiting(&c, "C's SELECT");
    // the locker reads and writes its table, and nothing else
    ok(&mut a, "INSERT INTO lk VALUES (0)");
    assert_eq!(ok(&mut a, "SELECT count(*) FROM lk"), ["1"]);
    assert_eq!(run(&mut a, "SELECT * FROM other"), Err(1100));
    assert_eq!(run(&mut a, "INSERT INTO other VALUES (1)"), Err(1100));
    assert_eq!(run(&mut a, "CREATE TABLE nl (a INT)"), Err(1100));
    assert_eq!(run(&mut a, "DROP TABLE nl"), Err(1100));
    // the locker's statements end, its locks do not
    still_waiting(&b, "B's INSERT after A's own statements");
    ok(&mut a, "UNLOCK TABLES");
    let (r, waited) = answer(&b);
    assert_eq!(r, Ok(Vec::new()));
    assert!(waited >= Duration::from_secs(1), "B waited {waited:?}");
    assert!(answer(&c).0.is_ok());
    assert_eq!(ok(&mut a, "SELECT count(*) FROM lk"), ["2"]);
    ok(&mut a, "SELECT * FROM other");
}

#[test]
fn a_read_lock_lets_others_read_and_holds_back_their_writes_until_disconnect() {
    let dir = unique_dir("read");
    let (_g, addr) = spawn(&dir);
    let mut a = connect(&addr);
    ok(&mut a, "CREATE TABLE lr (a INT)");
    ok(&mut a, "LOCK TABLES lr READ");
    let mut b = connect(&addr);
    assert_eq!(ok(&mut b, "SELECT count(*) FROM lr"), ["0"]);
    ok(&mut b, "LOCK TABLES lr READ");
    ok(&mut b, "UNLOCK TABLES");
    let w = in_background(b, "INSERT INTO lr VALUES (1)");
    still_waiting(&w, "B's INSERT under A's READ lock");
    assert_eq!(run(&mut a, "INSERT INTO lr VALUES (2)"), Err(1099));
    assert_eq!(run(&mut a, "UPDATE lr SET a = 3"), Err(1099));
    drop(a);
    assert_eq!(answer(&w).0, Ok(Vec::new()));
    let mut c = connect(&addr);
    assert_eq!(ok(&mut c, "SELECT a FROM lr"), ["1"]);
}

#[test]
fn a_waiter_gives_up_after_lock_wait_timeout_and_start_transaction_unlocks() {
    let dir = unique_dir("timeout");
    let (_g, addr) = spawn(&dir);
    let mut a = connect(&addr);
    let mut b = connect(&addr);
    ok(&mut a, "CREATE TABLE lt (a INT)");
    ok(&mut a, "LOCK TABLES lt WRITE");
    // the row-lock timeout does not apply to a table lock
    ok(&mut b, "SET innodb_lock_wait_timeout = 1");
    ok(&mut b, "SET lock_wait_timeout = 2");
    let t0 = Instant::now();
    assert_eq!(run(&mut b, "INSERT INTO lt VALUES (1)"), Err(1205));
    assert!(t0.elapsed() >= Duration::from_secs(2), "{:?}", t0.elapsed());
    ok(&mut a, "START TRANSACTION");
    ok(&mut b, "INSERT INTO lt VALUES (1)");
    ok(&mut a, "COMMIT");
    // a second LOCK TABLES gives up the first; a missing table is 1146
    ok(&mut a, "CREATE TABLE lu (a INT)");
    ok(&mut a, "LOCK TABLES lt WRITE");
    ok(&mut a, "LOCK TABLES lu WRITE");
    assert_eq!(run(&mut a, "SELECT * FROM lt"), Err(1100));
    ok(&mut b, "INSERT INTO lt VALUES (2)");
    assert_eq!(run(&mut a, "LOCK TABLES nosuch WRITE"), Err(1146));
    ok(&mut a, "UNLOCK TABLES");
}
