//! A MySQL prepared UPDATE / DELETE with `ORDER BY … LIMIT n` is logged as
//! the statement it ran as: the bound text dropped the clause on DELETE,
//! so a crash replayed it against every matching row.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

pub(crate) fn read_packet(s: &mut TcpStream) -> Vec<u8> {
    let mut hdr = [0u8; 4];
    s.read_exact(&mut hdr).unwrap();
    let len = usize::from(hdr[0]) | (usize::from(hdr[1]) << 8) | (usize::from(hdr[2]) << 16);
    let mut payload = vec![0u8; len];
    s.read_exact(&mut payload).unwrap();
    payload
}

pub(crate) fn write_packet(s: &mut TcpStream, seq: u8, payload: &[u8]) {
    let len = payload.len() as u32;
    s.write_all(&[len as u8, (len >> 8) as u8, (len >> 16) as u8, seq])
        .unwrap();
    s.write_all(payload).unwrap();
}

pub(crate) fn open(addr: &str) -> TcpStream {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    read_packet(&mut s);
    let caps: u32 = 0x0000_0200 | 0x0000_8000 | 0x0008_0000;
    let mut p = caps.to_le_bytes().to_vec();
    p.extend_from_slice(&16_777_215u32.to_le_bytes());
    p.push(0xff);
    p.extend_from_slice(&[0u8; 23]);
    p.extend_from_slice(b"anyone\0\0mysql_native_password\0");
    write_packet(&mut s, 1, &p);
    assert_eq!(read_packet(&mut s)[0], 0x00);
    s
}

/// One text-protocol statement; its rows as `|`-joined text.
pub(crate) fn query(s: &mut TcpStream, sql: &str) -> Vec<String> {
    let mut p = vec![0x03];
    p.extend_from_slice(sql.as_bytes());
    write_packet(s, 0, &p);
    let first = read_packet(s);
    assert_ne!(first[0], 0xff, "{sql}: {}", String::from_utf8_lossy(&first));
    if first[0] == 0x00 {
        return Vec::new();
    }
    let ncols = usize::from(first[0]);
    for _ in 0..=ncols {
        read_packet(s); // column definitions and their EOF
    }
    let mut rows = Vec::new();
    loop {
        let row = read_packet(s);
        if row[0] == 0xfe && row.len() < 9 {
            return rows;
        }
        let mut pos = 0;
        let mut cells = Vec::new();
        for _ in 0..ncols {
            let n = usize::from(row[pos]);
            cells.push(String::from_utf8_lossy(&row[pos + 1..pos + 1 + n]).into_owned());
            pos += 1 + n;
        }
        rows.push(cells.join("|"));
    }
}

/// PREPARE `sql` and EXECUTE it once with one INT parameter.
fn prepared(s: &mut TcpStream, sql: &str, value: i32) {
    let mut p = vec![0x16];
    p.extend_from_slice(sql.as_bytes());
    write_packet(s, 0, &p);
    let ok = read_packet(s);
    assert_eq!(ok[0], 0x00, "{sql}: {}", String::from_utf8_lossy(&ok));
    let id = u32::from_le_bytes(ok[1..5].try_into().unwrap());
    let ncols = u16::from_le_bytes(ok[5..7].try_into().unwrap());
    let nparams = u16::from_le_bytes(ok[7..9].try_into().unwrap());
    assert_eq!((ncols, nparams), (0, 1), "{sql}");
    read_packet(s); // the parameter definition
    read_packet(s); // its EOF
    let mut e = vec![0x17];
    e.extend_from_slice(&id.to_le_bytes());
    e.push(0);
    e.extend_from_slice(&1u32.to_le_bytes());
    e.extend_from_slice(&[0, 1, 0x03, 0]);
    e.extend_from_slice(&value.to_le_bytes());
    write_packet(s, 0, &e);
    let done = read_packet(s);
    assert_eq!(done[0], 0x00, "{sql}: {}", String::from_utf8_lossy(&done));
}

const READ: &str = "SELECT b FROM t ORDER BY b";

#[test]
fn a_prepared_write_keeps_its_row_limit_across_a_crash() {
    let dir = common::tmp_base().join(format!("spg-e2e-mysql-bound-limit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let spawn = || {
        common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .arg("-")
            .arg_path(&dir.join("d.wal"))
            .with_mysqlwire()
            .spawn()
    };
    let (raw, addrs) = spawn();
    let child = common::ChildGuard(raw);
    let mut s = open(addrs.mysqlwire.as_ref().unwrap());
    query(&mut s, "CREATE TABLE t (a INT, b INT)");
    query(
        &mut s,
        "INSERT INTO t VALUES (1, 1), (1, 2), (1, 3), (1, 4), (1, 5)",
    );
    prepared(&mut s, "DELETE FROM t WHERE a = ? ORDER BY b LIMIT 2", 1);
    prepared(
        &mut s,
        "UPDATE t SET b = b + 10 WHERE a = ? ORDER BY b DESC LIMIT 1",
        1,
    );
    let want = ["3", "4", "15"];
    assert_eq!(query(&mut s, READ), want);
    drop(s);
    drop(child);
    let (raw, addrs) = spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.mysqlwire.as_ref().unwrap());
    assert_eq!(query(&mut s, READ), want, "after a crash");
}
