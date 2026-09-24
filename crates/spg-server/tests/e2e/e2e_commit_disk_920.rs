//! 9.2.0 — what a commit costs the disk.
//!
//! An fsync of a write that makes a file longer also commits the file's
//! new size; an fsync of a write inside the file does not. Measured on
//! lx64's ext4, 200-byte records: 2.5 ms per write + fdatasync appending,
//! 0.8 ms writing into a zero-filled file — SPG's and PostgreSQL's cost of
//! a commit there, which was 75% of what put SPG 2.4x behind PostgreSQL on
//! sentori's ingest transaction. The WAL is now written with zeros ahead
//! of its records, as PostgreSQL's segments are, so a commit's write lands
//! inside the file.
//!
//! And the async-commit flusher woke for every statement inside a
//! transaction, so a server committing synchronously wrote durability
//! markers and fsynced on the flusher's schedule beside every commit's own
//! fsync. It wakes for a commit that skipped its fsync.
//!
//! Both are pinned by what the file holds, not by a clock.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(60);

fn unique_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = common::tmp_base().join(format!("spg-commit-disk-920-{tag}-{nanos}"));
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

fn spawn(dir: &std::path::Path) -> (common::ChildGuard, String) {
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .spawn();
    (common::ChildGuard(raw), addrs.pgwire.expect("pgwire"))
}

#[test]
fn a_commit_writes_inside_the_wal_file() {
    let dir = unique_dir("inside");
    let wal = dir.join("d.wal");
    let (_guard, addr) = spawn(&dir);
    let mut a = connect(&addr, &[]);
    ok(&mut a, "CREATE TABLE t (id INT)");
    let size = || std::fs::metadata(&wal).unwrap().len();
    let before = size();
    let records_before = common::wal_log_bytes(&wal).len();
    for i in 0..50 {
        ok(&mut a, "BEGIN");
        ok(&mut a, &format!("INSERT INTO t VALUES ({i})"));
        ok(&mut a, "COMMIT");
    }
    assert!(
        common::wal_log_bytes(&wal).len() > records_before,
        "the commits were logged"
    );
    assert_eq!(size(), before, "no commit changed the WAL file's size");
}

#[test]
fn transactions_committed_synchronously_wake_no_flusher() {
    let dir = unique_dir("flusher");
    let wal = dir.join("d.wal");
    let (_guard, addr) = spawn(&dir);
    let mut a = connect(&addr, &[]);
    ok(&mut a, "CREATE TABLE t (id INT)");
    for i in 0..5 {
        ok(&mut a, "BEGIN");
        ok(&mut a, &format!("INSERT INTO t VALUES ({i})"));
        ok(&mut a, "COMMIT");
    }
    // Past the flusher's interval (200 ms when awake), twice.
    std::thread::sleep(Duration::from_millis(500));
    ok(&mut a, "INSERT INTO t VALUES (99)");
    std::thread::sleep(Duration::from_millis(500));
    let log = common::wal_log_bytes(&wal);
    let mut markers = 0;
    let mut cur = 0usize;
    while cur + 9 <= log.len() {
        let raw = u32::from_le_bytes(log[cur..cur + 4].try_into().unwrap());
        let v3 = raw & 0xC000_0000 == 0xC000_0000;
        let len = (raw & if v3 { 0x3FFF_FFFF } else { 0x7FFF_FFFF }) as usize;
        let header = if v3 {
            9
        } else if raw & 0x8000_0000 != 0 {
            8
        } else {
            4
        };
        if v3 && log[cur + 8] == 0x02 {
            markers += 1;
        }
        cur += header + len;
    }
    assert!(cur > 0, "the instrument read the log");
    assert_eq!(
        markers, 0,
        "durability markers in a synchronously committed log"
    );
}
