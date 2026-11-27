//! 9.2.0 — a server given a data file and no WAL path logs to
//! `<data file>.wal`. It ran with no WAL and rewrote the whole snapshot on
//! every commit, so an INSERT cost more the more data there was (a batch of
//! 2500 rows took 10 ms on an empty table and 450 ms at 40,000 rows, debug
//! build).

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;

use spg_wire::{
    FRAME_HEADER_LEN, Frame, Op, WireValue, build_query, encode, parse_data_row,
    parse_data_row_batch,
};

fn read_frame(stream: &mut TcpStream) -> Frame {
    let mut header = [0u8; FRAME_HEADER_LEN];
    stream.read_exact(&mut header).expect("read header");
    let payload_len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
    let op = Op::from_byte(header[4]).expect("known op");
    let mut payload = vec![0u8; payload_len];
    if payload_len > 0 {
        stream.read_exact(&mut payload).expect("read payload");
    }
    Frame { op, payload }
}

fn send(stream: &mut TcpStream, sql: &str) -> Vec<Vec<WireValue>> {
    let mut out = Vec::new();
    encode(&build_query(sql), &mut out).unwrap();
    stream.write_all(&out).unwrap();
    let mut rows = Vec::new();
    loop {
        let f = read_frame(stream);
        match f.op {
            Op::RowDescription => {}
            Op::DataRow => rows.push(parse_data_row(&f).expect("row")),
            Op::DataRowBatch => rows.extend(parse_data_row_batch(&f).expect("batch")),
            Op::CommandComplete => break,
            other => panic!("{sql}: unexpected {other:?}"),
        }
    }
    rows
}

fn count(stream: &mut TcpStream, sql: &str) -> String {
    match send(stream, sql).first().and_then(|r| r.first()) {
        Some(WireValue::Int(n)) => n.to_string(),
        Some(WireValue::BigInt(n)) => n.to_string(),
        Some(WireValue::Text(t)) => t.clone(),
        other => panic!("{sql}: {other:?}"),
    }
}

/// `Child::kill` is SIGKILL: no shutdown checkpoint.
fn sigkill(child: &mut std::process::Child) {
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_data_file_alone_logs_beside_it() {
    let dir = common::tmp_base().join(format!("spg-default-wal-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("d.spgdb");
    let wal = dir.join("d.spgdb.wal");
    let spawn = || common::ServerBuilder::new().arg_path(&db).spawn();

    let (mut child, addrs) = spawn();
    let mut s = common::connect_to(&addrs.native);
    send(&mut s, "CREATE TABLE t (id int PRIMARY KEY, v text)");
    let snapshot = |db: &std::path::Path| {
        let m = std::fs::metadata(db).ok()?;
        Some((m.len(), m.modified().ok()?))
    };
    let before = snapshot(&db);
    for i in 0..200 {
        send(&mut s, &format!("INSERT INTO t VALUES ({i}, 'row {i}')"));
    }
    assert!(
        common::wal_log_bytes(&wal).len() > 200 * 20,
        "200 INSERTs are logged in {}",
        wal.display()
    );
    assert_eq!(
        snapshot(&db),
        before,
        "the snapshot was rewritten by the INSERTs"
    );

    // a crash: the rows come back from the log
    sigkill(&mut child);
    let (child, addrs) = spawn();
    let _guard = common::ChildGuard(child);
    let mut s = common::connect_to(&addrs.native);
    let rows = send(&mut s, "SELECT count(*) FROM t");
    assert!(
        matches!(
            rows.first().and_then(|r| r.first()),
            Some(WireValue::BigInt(200))
        ),
        "{rows:?}"
    );
}
