//! 9.2.0 — a full backup taken while a transaction is open restores that
//! transaction whole.
//!
//! A full backup is a snapshot of committed data and the WAL position it
//! was taken at; an incremental ships the WAL after that position. A
//! transaction open at the full backup had its first half before the
//! position and not in the snapshot, so a restore from the pair committed
//! only its second half. The full backup now ships the records the WAL
//! after its position needs in front of it (`handoff_preamble`).

use crate::common;
use spg_wire::{Frame, Op, build_query, encode};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(60);

fn native_frame(s: &mut TcpStream) -> Frame {
    let mut header = [0u8; spg_wire::FRAME_HEADER_LEN];
    s.read_exact(&mut header).unwrap();
    let len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
    let op = Op::from_byte(header[4]).unwrap();
    let mut payload = vec![0u8; len];
    if len > 0 {
        s.read_exact(&mut payload).unwrap();
    }
    Frame { op, payload }
}

/// Run a command over the native protocol; the count it completes with.
fn native_count(s: &mut TcpStream, sql: &str) -> u64 {
    let mut out = Vec::new();
    encode(&build_query(sql), &mut out).unwrap();
    s.write_all(&out).unwrap();
    let f = native_frame(s);
    assert_eq!(
        f.op,
        Op::CommandComplete,
        "{sql}: {:?}",
        spg_wire::parse_error_response(&f)
    );
    spg_wire::parse_command_complete(&f).unwrap()
}

/// RESTORE_DRILL.md step 1: a bundle's snapshot (if any) to the db file,
/// its WAL section appended to the WAL file.
fn apply_bundle(db: &Path, wal: &Path, bundle: &Path) {
    let bytes = std::fs::read(bundle).unwrap();
    let snap_len = u64::from_le_bytes(bytes[25..33].try_into().unwrap()) as usize;
    let snap_end = 33 + snap_len;
    let wal_len =
        u64::from_le_bytes(bytes[snap_end + 8..snap_end + 16].try_into().unwrap()) as usize;
    let section = &bytes[snap_end + 16..snap_end + 16 + wal_len];
    if snap_len > 0 {
        std::fs::write(db, &bytes[33..snap_end]).unwrap();
        std::fs::write(wal, section).unwrap();
    } else {
        let mut f = std::fs::OpenOptions::new().append(true).open(wal).unwrap();
        f.write_all(section).unwrap();
    }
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
fn a_full_backup_taken_mid_transaction_restores_all_of_it() {
    let dir = common::tmp_base().join(format!(
        "spg-backup-open-tx-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.db"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .spawn();
    let mut guard = common::ChildGuard(raw);
    let mut a = connect(&addrs.pgwire.clone().expect("pgwire"), &[]);
    let mut n = common::connect_to(&addrs.native);
    n.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    ok(&mut a, "CREATE SCHEMA s1");
    ok(&mut a, "CREATE TABLE s1.t (id INT)");
    ok(&mut a, "SET search_path = s1");
    ok(&mut a, "BEGIN");
    ok(&mut a, "INSERT INTO t VALUES (1)");
    let full = dir.join("full.bkp");
    let pivot = native_count(&mut n, &format!("BACKUP TO '{}'", full.display()));
    ok(&mut a, "INSERT INTO t VALUES (2)");
    ok(&mut a, "COMMIT");
    ok(&mut a, "INSERT INTO t VALUES (99)");
    let listing = "SELECT id FROM s1.t ORDER BY id";
    assert_eq!(ids(&mut a, listing), "1 2 99");
    let incr = dir.join("incr.bkp");
    native_count(
        &mut n,
        &format!("BACKUP TO '{}' INCREMENTAL SINCE {pivot}", incr.display()),
    );
    let _ = guard.0.kill();
    let _ = guard.0.wait();

    let (db, wal) = (dir.join("r.db"), dir.join("r.wal"));
    apply_bundle(&db, &wal, &full);
    apply_bundle(&db, &wal, &incr);
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&db)
        .arg("-")
        .arg_path(&wal)
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut r = connect(&addrs.pgwire.expect("pgwire"), &[]);
    assert_eq!(ids(&mut r, listing), "1 2 99");
}
