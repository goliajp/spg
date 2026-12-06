//! v7.39 (round 504) — result-set framing follows the capabilities the
//! CLIENT took, not the ones the server advertised.
//!
//! A real `mariadb:11` client could not read a single row out of SPG. Any
//! row-returning SELECT — `SELECT 1` included — died client-side with
//! `ERROR 2000 (HY000) Unknown or undefined error code`, while DDL and DML
//! went through and even returned proper MySQL error codes. Nothing was
//! logged, because from the server's side nothing had gone wrong.
//!
//! The handshake response was parsed into `client_capabilities` and then
//! dropped, so every encoder framed against `SERVER_CAPABILITIES` instead —
//! and that advertises CLIENT_DEPRECATE_EOF, which MariaDB's client library
//! does not implement. SPG therefore left out the EOF that closes the
//! column definitions for every client alive, and its own e2e suite pinned
//! that, because the suite asserted SPG's output rather than a measurement.
//!
//! Both expectations below are hexdumps off MariaDB 11 (`spg-bench-mariadb`)
//! answering `SELECT 1`, once per branch:
//!
//!   without CLIENT_DEPRECATE_EOF     with CLIENT_DEPRECATE_EOF
//!     01                               01                        column count
//!     03 64 65 66 …                    03 64 65 66 …             column def
//!     fe 00 00 02 00                   —                         (closes defs)
//!     01 31                            01 31                     row
//!     fe 00 00 02 00                   fe 00 00 02 00 00 00      terminator
//!
//! Note the second branch's terminator: an OK packet whose header is 0xfe,
//! not 0x00. The header is load-bearing — in that position a 0x00-headed
//! packet is a valid ROW whose first column is the empty string.

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

use crate::common;

const READ_TIMEOUT: Duration = Duration::from_secs(20);
const CLIENT_PROTOCOL_41: u32 = 0x0000_0200;
const CLIENT_SECURE_CONNECTION: u32 = 0x0000_8000;
const CLIENT_PLUGIN_AUTH: u32 = 0x0008_0000;
const CLIENT_DEPRECATE_EOF: u32 = 0x0100_0000;

fn unique_tmpdir(label: &str) -> PathBuf {
    let p = crate::common::tmp_base().join(format!(
        "spg-e2e-{label}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn read_packet(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut hdr = [0u8; 4];
    stream.read_exact(&mut hdr).expect("read header");
    let len = u32::from(hdr[0]) | (u32::from(hdr[1]) << 8) | (u32::from(hdr[2]) << 16);
    let mut payload = vec![0u8; len as usize];
    stream.read_exact(&mut payload).expect("read payload");
    (hdr[3], payload)
}

fn write_packet(stream: &mut TcpStream, seqno: u8, payload: &[u8]) {
    let len = payload.len() as u32;
    stream
        .write_all(&[len as u8, (len >> 8) as u8, (len >> 16) as u8, seqno])
        .unwrap();
    stream.write_all(payload).unwrap();
}

/// Walk the handshake taking exactly `caps`, leaving the stream in the
/// command phase.
fn auth_with(addr: &str, caps: u32) -> TcpStream {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    let (_seq, _greeting) = read_packet(&mut s);
    let mut payload = Vec::new();
    payload.extend_from_slice(&caps.to_le_bytes());
    payload.extend_from_slice(&16_777_215u32.to_le_bytes());
    payload.push(0xff);
    payload.extend_from_slice(&[0u8; 23]);
    payload.extend_from_slice(b"anyone\0");
    payload.push(0); // empty auth response → open mode accepts
    payload.extend_from_slice(b"mysql_native_password\0");
    write_packet(&mut s, 1, &payload);
    let (_seq, ok) = read_packet(&mut s);
    assert_eq!(ok[0], 0x00, "expected OK after auth, got {:#x}", ok[0]);
    s
}

fn send_query(s: &mut TcpStream, sql: &str) {
    let mut payload = Vec::with_capacity(1 + sql.len());
    payload.push(0x03); // COM_QUERY
    payload.extend_from_slice(sql.as_bytes());
    write_packet(s, 0, &payload);
}

fn spawn() -> (common::ChildGuard, String) {
    let dir = unique_tmpdir("deprecate-eof-504");
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_mysqlwire()
        .spawn();
    let addr = addrs.mysqlwire.expect("mysql-wire addr");
    (common::ChildGuard(child), addr)
}

/// Collect the packets `SELECT 1` produces, stopping at the first packet
/// that could be a terminator so the SHAPE is what gets asserted.
fn select_one_packets(s: &mut TcpStream) -> Vec<Vec<u8>> {
    send_query(s, "SELECT 1");
    let mut out = Vec::new();
    loop {
        let (_seq, pkt) = read_packet(s);
        let terminal = pkt[0] == 0xfe && pkt.len() < 9;
        out.push(pkt);
        // Two EOFs without the capability, one terminator with it; either
        // way the LAST packet of the set is a short 0xfe-headed one.
        if terminal && out.len() > 2 {
            let eofs = out.iter().filter(|p| p[0] == 0xfe && p.len() < 9).count();
            if eofs == 2 || out.len() == 4 {
                return out;
            }
        }
        assert!(out.len() < 12, "runaway result set: {out:?}");
    }
}

/// A client that does NOT take the capability — a `mariadb` CLI, and every
/// harness in this suite — must get both EOF markers.
#[test]
fn round504_a_client_without_deprecate_eof_gets_both_eof_markers() {
    let (_guard, addr) = spawn();
    let mut s = auth_with(
        &addr,
        CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH,
    );
    let pkts = select_one_packets(&mut s);
    assert_eq!(
        pkts.len(),
        5,
        "count / def / EOF / row / EOF — got {pkts:?}"
    );
    assert_eq!(pkts[0], vec![0x01], "one column");
    assert_eq!(
        pkts[2],
        vec![0xfe, 0x00, 0x00, 0x02, 0x00],
        "closes the defs"
    );
    assert_eq!(pkts[3], vec![0x01, b'1'], "the row");
    assert_eq!(
        pkts[4],
        vec![0xfe, 0x00, 0x00, 0x02, 0x00],
        "closes the rows"
    );
}

/// A client that DOES take it gets no intermediate marker, and a terminator
/// that is an OK packet under a 0xfe header.
#[test]
fn round504_a_client_with_deprecate_eof_gets_the_modern_framing() {
    let (_guard, addr) = spawn();
    let mut s = auth_with(
        &addr,
        CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH | CLIENT_DEPRECATE_EOF,
    );
    let pkts = select_one_packets(&mut s);
    assert_eq!(pkts.len(), 4, "count / def / row / OK — got {pkts:?}");
    assert_eq!(pkts[0], vec![0x01], "one column");
    assert_eq!(
        pkts[2],
        vec![0x01, b'1'],
        "the row, with no marker before it"
    );
    assert_eq!(
        pkts[3],
        vec![0xfe, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00],
        "OK-under-0xfe terminator"
    );
}

/// The two branches must agree on everything except the framing: same
/// column count, same column definition, same row bytes.
#[test]
fn round504_the_two_branches_carry_identical_data() {
    let (_guard, addr) = spawn();
    let mut plain = auth_with(
        &addr,
        CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH,
    );
    let mut modern = auth_with(
        &addr,
        CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH | CLIENT_DEPRECATE_EOF,
    );
    let a = select_one_packets(&mut plain);
    let b = select_one_packets(&mut modern);
    assert_eq!(a[0], b[0], "column count");
    assert_eq!(a[1], b[1], "column definition");
    assert_eq!(a[3], b[2], "row");
}

/// The same rule governs COM_FIELD_LIST, whose column definitions end in a
/// marker of their own.
#[test]
fn round504_com_field_list_terminator_follows_the_same_rule() {
    let (_guard, addr) = spawn();
    for (caps, want_header, label) in [
        (
            CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH,
            0xfe_u8,
            "without the capability",
        ),
        (
            CLIENT_PROTOCOL_41
                | CLIENT_SECURE_CONNECTION
                | CLIENT_PLUGIN_AUTH
                | CLIENT_DEPRECATE_EOF,
            0xfe_u8,
            "with the capability",
        ),
    ] {
        let mut s = auth_with(&addr, caps);
        send_query(&mut s, "CREATE TABLE IF NOT EXISTS fl504 (id INT NOT NULL)");
        let (_seq, ok) = read_packet(&mut s);
        assert_eq!(ok[0], 0x00, "DDL OK ({label})");

        let mut payload = vec![0x04]; // COM_FIELD_LIST
        payload.extend_from_slice(b"fl504\0");
        write_packet(&mut s, 0, &payload);
        let last = loop {
            let (_seq, pkt) = read_packet(&mut s);
            if pkt[0] == want_header && pkt.len() < 9 {
                break pkt;
            }
            assert_eq!(pkt[0], 0x03, "a column def starts with lenenc \"def\"");
        };
        assert_eq!(last[0], want_header, "terminator header ({label})");
    }
}

fn assert_warning_rows(stream: &mut TcpStream, modern: bool, count: u8, rows: usize) {
    let (_, columns) = read_packet(stream);
    assert_eq!(columns.len(), 1, "{columns:?}");
    for _ in 0..columns[0] {
        assert_eq!(read_packet(stream).1[0], 3);
    }
    if !modern {
        assert_eq!(read_packet(stream).1, [0xfe, 0, 0, 2, 0]);
    }
    for _ in 0..rows {
        assert_ne!(read_packet(stream).1[0], 0xfe);
    }
    let last = read_packet(stream).1;
    if modern {
        assert_eq!(last, [0xfe, 0, 0, 2, 0, count, 0]);
    } else {
        assert_eq!(last, [0xfe, count, 0, 2, 0]);
    }
}

fn prepare_no_params(stream: &mut TcpStream, sql: &str, modern: bool) -> [u8; 4] {
    prepare_with_warnings(stream, sql, modern, 0)
}

fn prepare_with_warnings(
    stream: &mut TcpStream,
    sql: &str,
    modern: bool,
    warnings: u16,
) -> [u8; 4] {
    let mut payload = vec![0x16];
    payload.extend_from_slice(sql.as_bytes());
    write_packet(stream, 0, &payload);
    let (_, reply) = read_packet(stream);
    assert_eq!(reply.len(), 12, "{reply:?}");
    assert_eq!(reply[0], 0);
    assert_eq!(&reply[7..10], &[0; 3]);
    assert_eq!(&reply[10..], &warnings.to_le_bytes());
    let cols = u16::from_le_bytes(reply[5..7].try_into().unwrap());
    for _ in 0..cols {
        assert_eq!(read_packet(stream).1[0], 3);
    }
    if cols > 0 && !modern {
        assert_eq!(read_packet(stream).1, [0xfe, 0, 0, 2, 0]);
    }
    reply[1..5].try_into().unwrap()
}

fn execute_no_params(stream: &mut TcpStream, id: [u8; 4]) {
    let mut payload = vec![0x17];
    payload.extend_from_slice(&id);
    payload.extend_from_slice(&[0, 1, 0, 0, 0]);
    write_packet(stream, 0, &payload);
}

#[test]
fn warning_counts_belong_to_the_execution_that_produced_them() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
        let mut s = auth_with(&addr, caps | if modern { CLIENT_DEPRECATE_EOF } else { 0 });

        let table = if modern {
            "warning_wire_modern"
        } else {
            "warning_wire_legacy"
        };
        send_query(&mut s, &format!("CREATE TABLE {table} (a INT(5) ZEROFILL)"));
        assert_ok_info(&mut s, 0, 2, 2, "");
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 2);

        send_query(&mut s, "DROP TABLE IF EXISTS warning_wire_missing");
        assert_eq!(read_packet(&mut s).1, [0, 0, 0, 2, 0, 1, 0]);
        for sql in [
            "SHOW WARNINGS",
            "SHOW COUNT(*) WARNINGS",
            "SELECT @@warning_count",
        ] {
            send_query(&mut s, sql);
            assert_warning_rows(&mut s, modern, 0, 1);
        }
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 0);

        send_query(&mut s, "SELECT 1/0");
        assert_warning_rows(&mut s, modern, 1, 1);
        let select = prepare_no_params(&mut s, "SELECT 1/0", modern);
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 0);
        execute_no_params(&mut s, select);
        assert_warning_rows(&mut s, modern, 1, 1);

        let drop = prepare_no_params(&mut s, "DROP TABLE IF EXISTS warning_wire_missing", modern);
        execute_no_params(&mut s, drop);
        assert_eq!(read_packet(&mut s).1, [0, 0, 0, 2, 0, 1, 0]);
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 1);
        send_query(&mut s, "SELECT 1");
        assert_warning_rows(&mut s, modern, 0, 1);
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 0);
    }
}

fn assert_ok_info(stream: &mut TcpStream, affected: u8, status: u8, warnings: u8, info: &str) {
    let (_, packet) = read_packet(stream);
    let mut expected = vec![0, affected, 0, status, 0, warnings, 0];
    if !info.is_empty() {
        expected.push(u8::try_from(info.len()).unwrap());
        expected.extend_from_slice(info.as_bytes());
    }
    assert_eq!(packet, expected);
}

#[test]
fn multi_row_insert_ok_info_reports_the_statement_counts() {
    let (_guard, addr) = spawn();
    let mut s = auth_with(
        &addr,
        CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH | CLIENT_DEPRECATE_EOF,
    );

    send_query(&mut s, "CREATE TABLE wire_info (a INT PRIMARY KEY, b INT)");
    assert_ok_info(&mut s, 0, 2, 0, "");
    send_query(&mut s, "INSERT INTO wire_info VALUES (1,10),(2,20)");
    assert_ok_info(&mut s, 2, 2, 0, "Records: 2  Duplicates: 0  Warnings: 0");
    let insert = prepare_no_params(&mut s, "INSERT INTO wire_info VALUES (3,30),(4,40)", true);
    execute_no_params(&mut s, insert);
    assert_ok_info(&mut s, 2, 2, 0, "Records: 2  Duplicates: 0  Warnings: 0");
    send_query(&mut s, "INSERT INTO wire_info VALUES (5,50)");
    assert_ok_info(&mut s, 1, 2, 0, "");
}

#[test]
fn update_ok_info_distinguishes_matched_and_changed_rows() {
    let (_guard, addr) = spawn();
    let mut s = auth_with(
        &addr,
        CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH | CLIENT_DEPRECATE_EOF,
    );
    send_query(&mut s, "CREATE TABLE wire_info (a INT PRIMARY KEY, b INT)");
    assert_ok_info(&mut s, 0, 2, 0, "");
    send_query(&mut s, "INSERT INTO wire_info VALUES (1,10)");
    assert_ok_info(&mut s, 1, 2, 0, "");

    send_query(&mut s, "UPDATE wire_info SET b=b+1 WHERE a=1");
    assert_ok_info(&mut s, 1, 2, 0, "Rows matched: 1  Changed: 1  Warnings: 0");
    let update = prepare_no_params(&mut s, "UPDATE wire_info SET b=b WHERE a=1", true);
    execute_no_params(&mut s, update);
    assert_ok_info(&mut s, 0, 2, 0, "Rows matched: 1  Changed: 0  Warnings: 0");
    send_query(&mut s, "UPDATE wire_info SET b=b+1 WHERE a=99");
    assert_ok_info(&mut s, 0, 2, 0, "Rows matched: 0  Changed: 0  Warnings: 0");

    send_query(&mut s, "BEGIN");
    assert_ok_info(&mut s, 0, 3, 0, "");
    execute_no_params(&mut s, update);
    assert_ok_info(&mut s, 0, 3, 0, "Rows matched: 1  Changed: 0  Warnings: 0");
    send_query(&mut s, "ROLLBACK");
    assert_ok_info(&mut s, 0, 2, 0, "");
}

#[test]
fn drop_database_counts_permanent_tables_and_views() {
    let (_guard, addr) = spawn();
    let mut s = auth_with(
        &addr,
        CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH,
    );
    send_query(&mut s, "CREATE DATABASE wire_drop_db");
    assert_ok_info(&mut s, 1, 2, 0, "");
    for sql in [
        "USE wire_drop_db",
        "CREATE TABLE t (a INT PRIMARY KEY)",
        "CREATE VIEW v AS SELECT a FROM t",
        "CREATE TEMPORARY TABLE tmp (a INT)",
    ] {
        send_query(&mut s, sql);
        assert_ok_info(&mut s, 0, 2, 0, "");
    }
    send_query(&mut s, "DROP DATABASE wire_drop_db");
    assert_ok_info(&mut s, 2, 2, 0, "");

    send_query(&mut s, "CREATE DATABASE wire_drop_db");
    assert_ok_info(&mut s, 1, 2, 0, "");
    let drop = prepare_no_params(&mut s, "DROP DATABASE wire_drop_db", false);
    execute_no_params(&mut s, drop);
    assert_ok_info(&mut s, 0, 2, 0, "");
}

#[test]
fn alter_add_int_column_reports_its_ddl_info_and_warnings() {
    let (_guard, addr) = spawn();
    let mut s = auth_with(
        &addr,
        CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH,
    );
    send_query(&mut s, "CREATE TABLE wire_alter (a INT PRIMARY KEY)");
    assert_ok_info(&mut s, 0, 2, 0, "");
    for value in [1, 2] {
        send_query(&mut s, &format!("INSERT INTO wire_alter VALUES ({value})"));
        assert_ok_info(&mut s, 1, 2, 0, "");
    }
    send_query(
        &mut s,
        "ALTER TABLE wire_alter ADD COLUMN padded INT(5) ZEROFILL",
    );
    assert_ok_info(&mut s, 0, 2, 2, "Records: 0  Duplicates: 0  Warnings: 2");
    send_query(&mut s, "SHOW WARNINGS");
    assert_warning_rows(&mut s, false, 0, 2);
}

#[test]
fn malformed_compound_intervals_set_execution_warning_count() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
        let mut s = auth_with(&addr, caps | if modern { CLIENT_DEPRECATE_EOF } else { 0 });
        let sql = "SELECT TIMESTAMP '2020-01-01 01:00:00' + INTERVAL '1:2:3' MINUTE_SECOND";

        send_query(&mut s, sql);
        assert_warning_rows(&mut s, modern, 1, 1);
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 1);

        let id = prepare_no_params(&mut s, sql, modern);
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 0);
        for _ in 0..2 {
            execute_no_params(&mut s, id);
            assert_warning_rows(&mut s, modern, 1, 1);
            send_query(&mut s, "SHOW WARNINGS");
            assert_warning_rows(&mut s, modern, 0, 1);
        }
    }
}

#[test]
fn numeric_declaration_warnings_belong_to_binary_prepare() {
    let (_guard, addr) = spawn();
    for modern in [false, true] {
        let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
        let mut s = auth_with(&addr, caps | if modern { CLIENT_DEPRECATE_EOF } else { 0 });
        let table = if modern { "decl_modern" } else { "decl_legacy" };
        let create = format!("CREATE TABLE {table} (a INT(5) ZEROFILL)");
        let alter = format!("ALTER TABLE {table} ADD COLUMN b INT(5) ZEROFILL");
        let drop = format!("DROP TABLE {table}");
        let id = prepare_with_warnings(&mut s, &create, modern, 2);
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 2);
        execute_no_params(&mut s, id);
        assert_ok_info(&mut s, 0, 2, 0, "");
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 0);

        let alter_id = prepare_with_warnings(&mut s, &alter, modern, 2);
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 2);
        execute_no_params(&mut s, alter_id);
        assert_ok_info(&mut s, 0, 2, 0, "Records: 0  Duplicates: 0  Warnings: 0");
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 0);

        send_query(&mut s, &drop);
        assert_ok_info(&mut s, 0, 2, 0, "");
        execute_no_params(&mut s, id);
        assert_ok_info(&mut s, 0, 2, 0, "");
        send_query(&mut s, "SHOW WARNINGS");
        assert_warning_rows(&mut s, modern, 0, 0);
    }
}
