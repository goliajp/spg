//! 9.2.0 — a MySQL column definition carries the character set and flags
//! MySQL 9.7 gives it: `binary` (63) for numbers, dates and times and
//! binary strings, with BLOB and BINARY for a BLOB, BINARY for a date or
//! time, and a varchar's length in bytes of utf8mb4. SPG sent every column
//! as utf8mb4 text, so a client decoded a BLOB's bytes as a string.

use std::net::TcpStream;
use std::time::Duration;

use crate::common;
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, exec_ok, is_result_eof, read_columns_eof, read_lenenc,
    read_lenenc_string, read_packet, send_query,
};
use crate::e2e_table_locks_920::unique_dir;

/// Each column's name, character set, length, type and flags.
fn defs(s: &mut TcpStream, sql: &str) -> Vec<(String, u16, u32, u8, u16)> {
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
            ("n".to_string(), 63, 11, 0x03, not_null),
            ("s".to_string(), 45, 40, 0xfd, 0),
            ("dt".to_string(), 63, 26, 0x07, binary),
            ("b".to_string(), 63, 16_777_215, 0xfc, blob | binary),
        ]
    );
}
