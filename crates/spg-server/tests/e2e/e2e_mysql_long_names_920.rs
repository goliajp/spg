//! 9.2.0 — a MySQL name longer than 64 characters is refused with 1059.
//!
//! Measured on MySQL 9.7.2: a table, column, index or database made with a
//! 65-character name, and a table named that long in a query, fail with
//! `ERROR 1059 (42000) Identifier name '…' is too long`; a 64-character
//! table name is made, and a longer column alias is accepted. SPG made the
//! long names, which a dump then could not restore into MySQL.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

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

fn connect(addr: &str) -> TcpStream {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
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

/// The first packet of the reply to `sql`, then the rest of a result set.
fn query(s: &mut TcpStream, sql: &str) -> Vec<u8> {
    let mut p = vec![0x03];
    p.extend_from_slice(sql.as_bytes());
    write_packet(s, 0, &p);
    let first = read_packet(s);
    if first[0] != 0x00 && first[0] != 0xff {
        // a result set: column definitions, EOF, rows, EOF
        let mut eofs = 0;
        while eofs < 2 {
            let pk = read_packet(s);
            if pk[0] == 0xfe && pk.len() < 9 {
                eofs += 1;
            }
        }
    }
    first
}

fn err(s: &mut TcpStream, sql: &str) -> (u16, String, String) {
    let e = query(s, sql);
    assert_eq!(e[0], 0xff, "{sql} should fail");
    (
        u16::from_le_bytes([e[1], e[2]]),
        String::from_utf8_lossy(&e[4..9]).into_owned(),
        String::from_utf8_lossy(&e[9..]).into_owned(),
    )
}

#[test]
fn names_over_64_characters_are_refused() {
    let dir = common::tmp_base().join(format!("spg-mysql-long-names-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addrs.mysqlwire.expect("mysql-wire addr"));

    let long = |p: &str| format!("{p}_{}", "a".repeat(65));
    let refused = |s: &mut TcpStream, sql: String, name: String| {
        assert_eq!(
            err(s, &sql),
            (
                1059,
                "42000".to_string(),
                format!("Identifier name '{name}' is too long")
            ),
            "{sql}"
        );
    };
    refused(
        &mut s,
        format!("CREATE TABLE {} (a int)", long("t")),
        long("t"),
    );
    refused(
        &mut s,
        format!("CREATE TABLE ok1 ({} int)", long("c")),
        long("c"),
    );
    refused(&mut s, format!("SELECT * FROM {}", long("t")), long("t"));
    refused(&mut s, format!("CREATE DATABASE {}", long("d")), long("d"));

    let t64 = format!("t64_{}", "a".repeat(60));
    assert_eq!(
        query(&mut s, &format!("CREATE TABLE {t64} (a int)"))[0],
        0x00
    );
    assert_ne!(
        query(&mut s, &format!("SELECT 1 AS {}", long("a")))[0],
        0xff
    );
    assert_eq!(query(&mut s, "CREATE TABLE ok2 (a int)")[0], 0x00);
    refused(
        &mut s,
        format!("CREATE INDEX {} ON ok2 (a)", long("i")),
        long("i"),
    );
    // a column a query names that long is only unknown
    assert_eq!(
        err(&mut s, &format!("SELECT {} FROM ok2", long("c"))).0,
        1054
    );
}
