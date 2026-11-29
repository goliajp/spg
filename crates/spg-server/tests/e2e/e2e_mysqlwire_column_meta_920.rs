//! 9.2.0 — a MySQL column definition carries the character set and flags
//! MySQL 9.7 gives it: `binary` (63) for numbers, dates and times and
//! binary strings, with BLOB and BINARY for a BLOB, BINARY for a date or
//! time, and a varchar's length in bytes of utf8mb4. SPG sent every column
//! as utf8mb4 text, so a client decoded a BLOB's bytes as a string.
//!
//! A temporal column is MySQL's type too: DATETIME for a datetime column
//! and for `now()`, TIMESTAMP for one declared so, TIME for a time, each as
//! long as its fractional seconds make it and with those as its decimals,
//! grouped or not. SPG sent TIMESTAMP of length 26 for all of them and a
//! time as a string; a prepared statement's time is MySQL's binary TIME.

use std::net::TcpStream;
use std::time::Duration;

use crate::common;
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, exec_ok, is_result_eof, read_columns_eof, read_lenenc,
    read_lenenc_string, read_packet, send_query,
};
use crate::e2e_table_locks_920::unique_dir;

/// Each column's name, character set, length, type, flags and decimals.
fn defs(s: &mut TcpStream, sql: &str) -> Vec<(String, u16, u32, u8, u16, u8)> {
    send_query(s, sql);
    let (_, cc) = read_packet(s);
    let (n, _) = read_lenenc(&cc, 0);
    let mut out = Vec::new();
    for _ in 0..n {
        let (_, def) = read_packet(s);
        let mut pos = 0;
        for _ in 0..4 {
            pos += read_lenenc_string(&def, pos).1;
        }
        let (name, used) = read_lenenc_string(&def, pos);
        pos += used;
        pos += read_lenenc_string(&def, pos).1 + 1;
        let charset = u16::from_le_bytes([def[pos], def[pos + 1]]);
        let length = u32::from_le_bytes(def[pos + 2..pos + 6].try_into().unwrap());
        let flags = u16::from_le_bytes([def[pos + 7], def[pos + 8]]);
        out.push((
            String::from_utf8(name).unwrap(),
            charset,
            length,
            def[pos + 6],
            flags,
            def[pos + 9],
        ));
    }
    read_columns_eof(s);
    while !is_result_eof(&read_packet(s).1) {}
    out
}

#[test]
fn a_column_definition_carries_mysql_s_charset_and_flags() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    exec_ok(
        &mut my,
        "CREATE TABLE t (n int NOT NULL, s varchar(10), dt datetime, b blob)",
    );
    exec_ok(&mut my, "INSERT INTO t VALUES (1, 'x', NULL, x'00ff')");
    let (not_null, blob, binary) = (0x01, 0x10, 0x80);
    assert_eq!(
        defs(&mut my, "SELECT n, s, dt, b FROM t"),
        [
            ("n".to_string(), 63, 11, 0x03, not_null, 0),
            ("s".to_string(), 45, 40, 0xfd, 0, 0),
            ("dt".to_string(), 63, 19, 0x0c, binary, 0),
            ("b".to_string(), 63, 16_777_215, 0xfc, blob | binary, 0),
        ]
    );
}

const TIMESTAMP: u8 = 0x07;
const TIME: u8 = 0x0b;
const DATETIME: u8 = 0x0c;

#[test]
fn a_temporal_column_is_of_mysql_s_type() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    exec_ok(
        &mut my,
        "CREATE TABLE t (a datetime, b timestamp, d time, e datetime(3), f time(2))",
    );
    exec_ok(
        &mut my,
        "INSERT INTO t VALUES ('2024-01-02 03:04:05', '2024-01-02 03:04:05', '03:04:05', \
         '2024-01-02 03:04:05.123', '01:02:03.45')",
    );
    let kinds = |sql: &str, my: &mut _| -> Vec<(u8, u32, u8)> {
        defs(my, sql)
            .into_iter()
            .map(|(_, _, len, ty, _, decimals)| (ty, len, decimals))
            .collect()
    };
    let want = [
        (DATETIME, 19, 0),
        (TIMESTAMP, 19, 0),
        (TIME, 10, 0),
        (DATETIME, 23, 3),
        (TIME, 13, 2),
        (DATETIME, 19, 0),
    ];
    assert_eq!(kinds("SELECT a, b, d, e, f, now() FROM t", &mut my), want);
    // `*` and `t.*` carry each column's declaration as naming it does
    let columns = &want[..5];
    assert_eq!(kinds("SELECT * FROM t", &mut my), columns);
    assert_eq!(kinds("SELECT t.* FROM t", &mut my), columns);
    let grouped = "SELECT a, b, d, e, f, MAX(b) FROM t GROUP BY a, b, d, e, f";
    let want = [
        (DATETIME, 19, 0),
        (TIMESTAMP, 19, 0),
        (TIME, 10, 0),
        (DATETIME, 23, 3),
        (TIME, 13, 2),
        (TIMESTAMP, 19, 0),
    ];
    assert_eq!(kinds(grouped, &mut my), want);
}

/// MySQL's binary TIME: length, sign, days, hours, minutes, seconds and
/// microseconds when there are any.
#[test]
fn a_prepared_time_is_mysql_s_binary_time() {
    use crate::e2e_mysqlwire_stmt::{
        auth_open, read_packet, send_prepare, send_query, spawn, write_packet,
    };
    let (_guard, addr) = spawn();
    let mut s = auth_open(&addr);
    for q in [
        "CREATE TABLE t (f time(2))",
        "INSERT INTO t VALUES ('01:02:03.45')",
    ] {
        send_query(&mut s, q);
        let _ = read_packet(&mut s);
    }
    send_prepare(&mut s, "SELECT f FROM t");
    let (_, ok) = read_packet(&mut s);
    let stmt_id = u32::from_le_bytes(ok[1..5].try_into().unwrap());
    for _ in 0..=u16::from_le_bytes(ok[5..7].try_into().unwrap()) {
        let _ = read_packet(&mut s);
    }
    let mut exec = vec![0x17];
    exec.extend_from_slice(&stmt_id.to_le_bytes());
    exec.push(0);
    exec.extend_from_slice(&1u32.to_le_bytes());
    write_packet(&mut s, 0, &exec);
    for _ in 0..3 {
        let _ = read_packet(&mut s); // count, definition, EOF
    }
    let (_, row) = read_packet(&mut s);
    let at = 1 + (1 + 7 + 2) / 8;
    let mut want = vec![12, 0, 0, 0, 0, 0, 1, 2, 3];
    want.extend_from_slice(&450_000u32.to_le_bytes());
    assert_eq!(&row[at..at + 13], want.as_slice());
}
