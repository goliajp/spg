//! 9.2.0 — the native protocol runs a statement of an open transaction
//! next to other connections' statements, and again alone when it writes
//! the committed database (here: a serial column's sequence). Both kinds
//! land in the transaction and survive a restart through the WAL.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use spg_wire::{Frame, Op, build_query, encode};

const READ_TIMEOUT: Duration = Duration::from_secs(30);

fn unique_dir() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = common::tmp_base().join(format!("spg-native-sections-920-{nanos}"));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn spawn(dir: &Path) -> (common::ChildGuard, TcpStream) {
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .spawn();
    let s = common::connect_to(&addrs.native);
    s.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    (common::ChildGuard(raw), s)
}

fn read_frame(s: &mut TcpStream) -> Frame {
    let mut header = [0u8; spg_wire::FRAME_HEADER_LEN];
    s.read_exact(&mut header).expect("frame header");
    let len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
    let op = Op::from_byte(header[4]).expect("known op");
    let mut payload = vec![0u8; len];
    if len > 0 {
        s.read_exact(&mut payload).expect("frame payload");
    }
    Frame { op, payload }
}

/// Run `sql`; the rows it returned, or its error.
fn run(s: &mut TcpStream, sql: &str) -> Result<usize, String> {
    let mut out = Vec::new();
    encode(&build_query(sql), &mut out).unwrap();
    s.write_all(&out).unwrap();
    let mut rows = 0;
    loop {
        let f = read_frame(s);
        match f.op {
            Op::DataRow => rows += 1,
            Op::DataRowBatch => rows += spg_wire::parse_data_row_batch(&f).unwrap().len(),
            Op::CommandComplete => return Ok(rows),
            Op::ErrorResponse => {
                return Err(spg_wire::parse_error_response(&f)
                    .unwrap_or("<undecodable>")
                    .to_string());
            }
            _ => {}
        }
    }
}

fn ok(s: &mut TcpStream, sql: &str) -> usize {
    run(s, sql).unwrap_or_else(|e| panic!("{sql}: {e}"))
}

#[test]
fn a_native_transaction_mixes_read_and_write_sections_and_recovers() {
    let dir = unique_dir();
    {
        let (_guard, mut s) = spawn(&dir);
        ok(&mut s, "CREATE TABLE s (id SERIAL PRIMARY KEY, v INT)");
        ok(&mut s, "CREATE TABLE p (v INT)");
        ok(&mut s, "BEGIN");
        ok(&mut s, "INSERT INTO p VALUES (1)");
        ok(&mut s, "INSERT INTO s (v) VALUES (10)");
        ok(&mut s, "INSERT INTO p VALUES (2)");
        ok(&mut s, "COMMIT");
        assert_eq!(ok(&mut s, "SELECT v FROM p"), 2);
        assert_eq!(ok(&mut s, "SELECT id FROM s WHERE id = 1"), 1);
    }
    let (_guard, mut s) = spawn(&dir);
    assert_eq!(ok(&mut s, "SELECT v FROM p"), 2, "recovered from the WAL");
    assert_eq!(ok(&mut s, "SELECT id FROM s WHERE id = 1"), 1);
    assert_eq!(
        ok(&mut s, "SELECT v FROM s WHERE id = 1"),
        1,
        "the sequence advanced once"
    );
}

/// A COMMIT in an aborted transaction is logged as the ROLLBACK it ran as
/// (see `e2e_aborted_commit_920`).
#[test]
fn a_native_commit_after_a_failure_stays_rolled_back_after_a_restart() {
    let dir = unique_dir();
    {
        let (_guard, mut s) = spawn(&dir);
        ok(&mut s, "CREATE TABLE t (id INT PRIMARY KEY)");
        ok(&mut s, "BEGIN");
        ok(&mut s, "INSERT INTO t VALUES (1)");
        assert!(run(&mut s, "INSERT INTO t VALUES (1)").is_err());
        ok(&mut s, "COMMIT");
        assert_eq!(ok(&mut s, "SELECT id FROM t"), 0);
    }
    let (_guard, mut s) = spawn(&dir);
    assert_eq!(ok(&mut s, "SELECT id FROM t"), 0, "the replay committed it");
}
