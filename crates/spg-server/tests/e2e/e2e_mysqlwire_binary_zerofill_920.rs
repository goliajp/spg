//! 9.2.0 — a ZEROFILL column through the binary protocol (COM_STMT_PREPARE,
//! COM_STMT_EXECUTE) is sent as MySQL 9.7.4 sends it: an integer or a float
//! as its binary value, unpadded, in a column definition flagged UNSIGNED and
//! ZEROFILL with the declared width as its length, from which the client pads
//! (`int(5) zerofill` is LONG, length 5, flags 0x60); a DECIMAL, sent as text,
//! comes padded to its length (`decimal(8,2) zerofill` 1.5 is `000001.50`).
//! A derived table and a WITH query keep the flag; a UNION, a scalar subquery
//! and COALESCE drop it.

use std::net::TcpStream;

use crate::common;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok};
use crate::e2e_mysqlwire_stmt::{read_lenenc_string, read_packet, write_packet};

/// A column definition's character set, length, type, flags and decimals.
type Def = (u16, u32, u8, u16, u8);
type Row = Vec<Option<Vec<u8>>>;

const LONG: u8 = 0x03;
const UNSIGNED_ZEROFILL: u16 = 0x60;
const ZEROFILL: u16 = 0x40;

fn parse_def(def: &[u8]) -> Def {
    let mut at = 0;
    for _ in 0..6 {
        at += read_lenenc_string(def, at).1;
    }
    at += 1;
    let charset = u16::from_le_bytes([def[at], def[at + 1]]);
    let length = u32::from_le_bytes(def[at + 2..at + 6].try_into().unwrap());
    let flags = u16::from_le_bytes([def[at + 7], def[at + 8]]);
    (charset, length, def[at + 6], flags, def[at + 9])
}

fn defs(s: &mut TcpStream, n: usize) -> Vec<Def> {
    let out = (0..n).map(|_| parse_def(&read_packet(s).1)).collect();
    if n > 0 {
        let _ = read_packet(s); // EOF
    }
    out
}

/// The definitions COM_STMT_PREPARE and COM_STMT_EXECUTE send for `sql`,
/// and its rows, each value as its bytes.
fn prepared(s: &mut TcpStream, sql: &str) -> (Vec<Def>, Vec<Def>, Vec<Row>) {
    let mut p = vec![0x16];
    p.extend_from_slice(sql.as_bytes());
    write_packet(s, 0, &p);
    let (_, ok) = read_packet(s);
    assert_eq!(ok[0], 0, "{sql}: {}", String::from_utf8_lossy(&ok));
    let id = u32::from_le_bytes(ok[1..5].try_into().unwrap());
    let columns = usize::from(u16::from_le_bytes(ok[5..7].try_into().unwrap()));
    let at_prepare = defs(s, columns);
    let mut exec = vec![0x17];
    exec.extend_from_slice(&id.to_le_bytes());
    exec.push(0);
    exec.extend_from_slice(&1u32.to_le_bytes());
    write_packet(s, 0, &exec);
    let (_, count) = read_packet(s);
    let at_execute = defs(s, usize::from(count[0]));
    let mut rows = Vec::new();
    loop {
        let (_, row) = read_packet(s);
        if row[0] == 0xfe && row.len() < 9 {
            break;
        }
        let nulls = &row[1..1 + (at_execute.len() + 9) / 8];
        let mut at = 1 + nulls.len();
        let mut values = Vec::new();
        for (i, &(_, _, ty, _, _)) in at_execute.iter().enumerate() {
            if nulls[(i + 2) / 8] >> ((i + 2) % 8) & 1 == 1 {
                values.push(None);
                continue;
            }
            let (bytes, used) = match ty {
                0x01 => (row[at..at + 1].to_vec(), 1),
                0x02 => (row[at..at + 2].to_vec(), 2),
                0x03 | 0x04 | 0x09 => (row[at..at + 4].to_vec(), 4),
                0x05 | 0x08 => (row[at..at + 8].to_vec(), 8),
                _ => read_lenenc_string(&row, at),
            };
            at += used;
            values.push(Some(bytes));
        }
        rows.push(values);
    }
    (at_prepare, at_execute, rows)
}

fn le(v: impl AsRef<[u8]>) -> Option<Vec<u8>> {
    Some(v.as_ref().to_vec())
}

#[test]
fn a_zerofill_column_is_sent_binary_and_flagged_for_the_client_to_pad() {
    let dir = crate::e2e_table_locks_920::unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut s = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    exec_ok(
        &mut s,
        "create table zf (id int, z int(5) zerofill, u int unsigned zerofill, \
         t tinyint(3) zerofill, b bigint(12) zerofill, d decimal(8,2) zerofill, \
         f float(7,3) zerofill, g double zerofill, m mediumint(6) zerofill, \
         s smallint(4) zerofill)",
    );
    exec_ok(
        &mut s,
        "insert into zf values (1, 7, 7, 7, 7, 1.5, 1.5, 1.5, 7, 7), \
         (2, 123456, 4294967295, 255, 123456789012345, 123456.78, 1234.567, 2.25, 8388607, 65535), \
         (3, null, null, null, null, null, null, null, null, null)",
    );

    let z = (63, 5, LONG, UNSIGNED_ZEROFILL, 0);
    let (at_prepare, at_execute, rows) = prepared(&mut s, "select z from zf order by id");
    assert_eq!((at_prepare, at_execute), (vec![z], vec![z]));
    assert_eq!(
        rows,
        [
            vec![le(7_i32.to_le_bytes())],
            vec![le(123_456_i32.to_le_bytes())],
            vec![None]
        ]
    );

    let (_, at_execute, rows) = prepared(&mut s, "select z, u, t, b, m, s from zf order by id");
    assert_eq!(
        at_execute,
        [
            z,
            (63, 10, LONG, UNSIGNED_ZEROFILL, 0),
            (63, 3, 0x01, UNSIGNED_ZEROFILL, 0),
            (63, 12, 0x08, UNSIGNED_ZEROFILL, 0),
            (63, 6, 0x09, UNSIGNED_ZEROFILL, 0),
            (63, 4, 0x02, UNSIGNED_ZEROFILL, 0),
        ]
    );
    assert_eq!(
        rows[..2],
        [
            vec![
                le(7_i32.to_le_bytes()),
                le(7_u32.to_le_bytes()),
                le([7]),
                le(7_u64.to_le_bytes()),
                le(7_i32.to_le_bytes()),
                le(7_u16.to_le_bytes()),
            ],
            vec![
                le(123_456_i32.to_le_bytes()),
                le(u32::MAX.to_le_bytes()),
                le([255]),
                le(123_456_789_012_345_u64.to_le_bytes()),
                le(8_388_607_i32.to_le_bytes()),
                le(u16::MAX.to_le_bytes()),
            ],
        ]
    );

    let (_, at_execute, rows) = prepared(&mut s, "select d, f, g from zf order by id");
    assert_eq!(
        at_execute,
        [
            (63, 9, 0xf6, UNSIGNED_ZEROFILL, 2),
            (63, 7, 0x04, UNSIGNED_ZEROFILL, 3),
            (63, 22, 0x05, UNSIGNED_ZEROFILL, 31),
        ]
    );
    assert_eq!(
        rows[..2],
        [
            vec![
                le("000001.50"),
                le(1.5_f32.to_le_bytes()),
                le(1.5_f64.to_le_bytes())
            ],
            vec![
                le("123456.78"),
                le(1234.567_f32.to_le_bytes()),
                le(2.25_f64.to_le_bytes())
            ],
        ]
    );

    for sql in [
        "select z from (select z from zf) x order by z",
        "with c as (select z from zf) select z from c order by z",
    ] {
        let (at_prepare, at_execute, rows) = prepared(&mut s, sql);
        assert_eq!((at_prepare, at_execute), (vec![z], vec![z]), "{sql}");
        assert_eq!(rows[1], [le(7_i32.to_le_bytes())], "{sql}");
    }

    for sql in [
        "select z from zf where id = 1 union select z from zf where id = 1",
        "select (select z from zf where id = 1)",
        "select coalesce(z) from zf where id = 1",
    ] {
        let (_, at_execute, rows) = prepared(&mut s, sql);
        assert_eq!(at_execute[0].3 & ZEROFILL, 0, "{sql}: {at_execute:?}");
        assert_eq!(rows, [vec![le(7_i32.to_le_bytes())]], "{sql}");
    }
}
