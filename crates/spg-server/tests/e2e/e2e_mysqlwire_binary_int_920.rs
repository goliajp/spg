//! 9.2.0 — an integer in a binary-protocol row is as wide as its column
//! definition says, and a MySQL integer expression that can pass INT's
//! range is declared BIGINT as MySQL 9.7 declares it. SPG declared `i + 1` and `max(i) + 1` LONG
//! (4 bytes) and sent an 8-byte BIGINT, so a prepared-statement client
//! read every later column of the row from the wrong offset; and `-i` at
//! INT's minimum failed with integer out of range, where MySQL answers
//! 2147483648.

use crate::e2e_mysqlwire_stmt::{
    auth_open, read_lenenc_string, read_packet, send_prepare, send_query, spawn, write_packet,
};

const LONG: u8 = 0x03;
const LONGLONG: u8 = 0x08;

/// The column type of a column definition packet.
fn column_type(def: &[u8]) -> u8 {
    let mut at = 0;
    for _ in 0..6 {
        at += read_lenenc_string(def, at).1;
    }
    // 0x0c, charset (2), length (4), then the type
    def[at + 1 + 2 + 4]
}

/// The prepared statement's row, each value decoded at its declared width.
fn executed(sql: &str) -> Vec<(u8, i64)> {
    let setup = [
        "CREATE TABLE m (i int, j int)",
        "INSERT INTO m VALUES (2147483647, -2147483648)",
    ];
    raw_row(&setup, sql)
        .into_iter()
        .map(|(ty, b)| match ty {
            LONGLONG => (ty, i64::from_le_bytes(b.try_into().unwrap())),
            LONG => (ty, i64::from(i32::from_le_bytes(b.try_into().unwrap()))),
            other => panic!("type {other:#x}"),
        })
        .collect()
}

/// Each column's type and the bytes of its value in the prepared statement's row.
pub(crate) fn raw_row(setup: &[&str], sql: &str) -> Vec<(u8, Vec<u8>)> {
    let (_guard, addr) = spawn();
    let mut s = auth_open(&addr);
    for q in setup {
        send_query(&mut s, q);
        let (_, ok) = read_packet(&mut s);
        assert_eq!(ok[0], 0, "{q}: {}", String::from_utf8_lossy(&ok));
    }
    send_prepare(&mut s, sql);
    let (_, ok) = read_packet(&mut s);
    assert_eq!(ok[0], 0, "{sql}: {}", String::from_utf8_lossy(&ok));
    let stmt_id = u32::from_le_bytes(ok[1..5].try_into().unwrap());
    let columns = u16::from_le_bytes(ok[5..7].try_into().unwrap());
    assert_ne!(columns, 0, "{sql}");
    for _ in 0..=columns {
        let _ = read_packet(&mut s);
    }
    let mut exec = vec![0x17];
    exec.extend_from_slice(&stmt_id.to_le_bytes());
    exec.push(0);
    exec.extend_from_slice(&1u32.to_le_bytes());
    write_packet(&mut s, 0, &exec);
    let (_, count) = read_packet(&mut s);
    assert_ne!(count[0], 0xff, "{sql}: {}", String::from_utf8_lossy(&count));
    let n = usize::from(count[0]);
    let types: Vec<u8> = (0..n)
        .map(|_| column_type(&read_packet(&mut s).1))
        .collect();
    let _ = read_packet(&mut s); // EOF
    let (_, row) = read_packet(&mut s);
    let mut at = 1 + (n + 7 + 2) / 8;
    types
        .into_iter()
        .map(|ty| {
            let width = match ty {
                0x01 => 1,
                0x02 | 0x0d => 2,
                0x03 | 0x09 => 4,
                LONGLONG => 8,
                0x0c => 1 + usize::from(row[at]),
                // a DECIMAL is its text, its length first
                0xf6 | 0xfd => 1 + usize::from(row[at]),
                other => panic!("type {other:#x}"),
            };
            at += width;
            (ty, row[at - width..at].to_vec())
        })
        .collect()
}

#[test]
fn an_integer_is_as_wide_as_its_column_says() {
    assert_eq!(
        executed("SELECT i + 1, -i, -j, 1, i % 2, i FROM m"),
        [
            (LONGLONG, 2_147_483_648),
            (LONGLONG, -2_147_483_647),
            (LONGLONG, 2_147_483_648),
            // a constant is LONGLONG, as MySQL declares it
            (LONGLONG, 1),
            (LONGLONG, 1),
            (LONG, 2_147_483_647),
        ]
    );
    assert_eq!(
        executed("SELECT max(i) + 1, i FROM m GROUP BY i"),
        [(LONGLONG, 2_147_483_648), (LONG, 2_147_483_647)]
    );
    // a compiled filter negates as the projection does
    assert_eq!(
        executed("SELECT i FROM m WHERE -j > 0"),
        [(LONG, 2_147_483_647)]
    );
}

/// MySQL sends a column of each integer type, and YEAR, as that type at its own
/// width: TINYINT 1 byte, SMALLINT and YEAR 2, MEDIUMINT and INT 4, BIGINT 8,
/// UNSIGNED or not. SPG sent them as its widened storage type (TINYINT a
/// SMALLINT, INT UNSIGNED a BIGINT, BIGINT UNSIGNED a DECIMAL as text, YEAR a
/// string), so a client reading the binary protocol misread them.
#[test]
fn each_integer_type_is_sent_at_its_own_width() {
    let setup = [
        "CREATE TABLE w (a tinyint, au tinyint unsigned, bu smallint unsigned, \
         c mediumint, cu mediumint unsigned, du int unsigned, eu bigint unsigned, y year, i int)",
        "INSERT INTO w VALUES (-1, 255, 65535, -8388608, 16777215, 4294967295, \
         18446744073709551615, 2020, 7)",
    ];
    let ff = |n: usize| vec![0xff; n];
    assert_eq!(
        raw_row(
            &setup,
            "SELECT a, au, bu, c, cu, du, eu, y, i, max(du), (SELECT a FROM w) FROM w GROUP BY a, au, bu, c, cu, du, eu, y, i"
        ),
        [
            (0x01, ff(1)),
            (0x01, ff(1)),
            (0x02, ff(2)),
            (0x09, (-8_388_608_i32).to_le_bytes().to_vec()),
            (0x09, 16_777_215_i32.to_le_bytes().to_vec()),
            (LONG, ff(4)),
            (LONGLONG, ff(8)),
            (0x0d, 2020_u16.to_le_bytes().to_vec()),
            (LONG, 7_i32.to_le_bytes().to_vec()),
            (LONG, ff(4)),
            (0x01, ff(1)),
        ]
    );
}
