//! A hexadecimal or bit literal where MySQL takes a truth value is the
//! number its bytes make, over the text protocol and prepared statements
//! alike (MySQL 9.7.4): the same rows and the same warnings, and in a
//! strict write the same error 1292.

use std::net::TcpStream;

use crate::e2e_mysqlwire_column_meta_920::parse_def;
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, err_parts, exec_ok, is_result_eof, query_rows, read_columns_eof,
    read_lenenc, read_lenenc_string, read_packet, read_rows, send_query, spawn, write_packet,
};

const X9: &str = "0x010203040506070809";
const X9W: &str = "Truncated incorrect BINARY value: 'x'010203040506070809''";

pub(crate) type Rows = Vec<Vec<Option<String>>>;

/// What a statement answers: its rows, OK, or the error code.
#[derive(Debug, PartialEq)]
enum Got {
    Rows(Rows),
    Done,
    Failed(u16),
}

fn text(s: &mut TcpStream, sql: &str) -> Got {
    send_query(s, sql);
    let (_, first) = read_packet(s);
    match first[0] {
        0xff => Got::Failed(err_parts(&first).0),
        0x00 => Got::Done,
        _ => Got::Rows(read_rows(s, &first)),
    }
}

/// One binary row, its values read as the column types say.
pub(crate) fn binary_row(row: &[u8], types: &[(u8, u16)]) -> Vec<Option<String>> {
    let mut at = 1 + (types.len() + 9) / 8;
    let mut out = Vec::new();
    for (k, (ty, flags)) in types.iter().enumerate() {
        if row[1 + (k + 2) / 8] & (1 << ((k + 2) % 8)) != 0 {
            out.push(None);
            continue;
        }
        let size = match ty {
            0x01 => 1,
            0x02 | 0x0d => 2,
            0x03 | 0x09 => 4,
            0x08 => 8,
            _ => 0,
        };
        if size > 0 {
            let mut bytes = [0u8; 8];
            bytes[..size].copy_from_slice(&row[at..at + size]);
            let negative = flags & 0x20 == 0 && row[at + size - 1] & 0x80 != 0;
            if negative {
                bytes[size..].fill(0xff);
            }
            out.push(Some(i64::from_le_bytes(bytes).to_string()));
            at += size;
        } else {
            let (v, used) = read_lenenc_string(row, at);
            out.push(Some(String::from_utf8(v).unwrap()));
            at += used;
        }
    }
    out
}

fn prepared(s: &mut TcpStream, sql: &str) -> Got {
    let mut prepare = vec![0x16];
    prepare.extend_from_slice(sql.as_bytes());
    write_packet(s, 0, &prepare);
    let (_, ok) = read_packet(s);
    if ok[0] == 0xff {
        return Got::Failed(err_parts(&ok).0);
    }
    let columns = u16::from_le_bytes([ok[5], ok[6]]);
    assert_eq!(u16::from_le_bytes([ok[7], ok[8]]), 0, "{sql}");
    if columns > 0 {
        for _ in 0..columns {
            read_packet(s);
        }
        read_columns_eof(s);
    }
    let mut execute = vec![0x17];
    execute.extend_from_slice(&ok[1..5]);
    execute.extend_from_slice(&[0, 1, 0, 0, 0]);
    write_packet(s, 0, &execute);
    let (_, first) = read_packet(s);
    let got = match first[0] {
        0xff => Got::Failed(err_parts(&first).0),
        0x00 => Got::Done,
        _ => {
            let (n, _) = read_lenenc(&first, 0);
            let types: Vec<(u8, u16)> = (0..n)
                .map(|_| {
                    let (_, _, _, ty, flags, _) = parse_def(&read_packet(s).1);
                    (ty, flags)
                })
                .collect();
            read_columns_eof(s);
            let mut rows = Vec::new();
            loop {
                let (_, row) = read_packet(s);
                if is_result_eof(&row) {
                    break;
                }
                rows.push(binary_row(&row, &types));
            }
            Got::Rows(rows)
        }
    };
    let mut close = vec![0x19];
    close.extend_from_slice(&ok[1..5]);
    write_packet(s, 0, &close);
    got
}

fn warnings(s: &mut TcpStream) -> Vec<String> {
    query_rows(s, "SHOW WARNINGS")
        .into_iter()
        .map(|r| format!("{} {}", r[1].as_deref().unwrap(), r[2].as_deref().unwrap()))
        .collect()
}

fn x9(n: usize) -> Vec<String> {
    vec![format!("1292 {X9W}"); n]
}

/// `rows` written as `1,0|2,0`, NULL as `NULL`.
pub(crate) fn shown(rows: &Rows) -> String {
    rows.iter()
        .map(|r| {
            r.iter()
                .map(|v| v.as_deref().unwrap_or("NULL"))
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect::<Vec<_>>()
        .join("|")
}

fn setup(s: &mut TcpStream) {
    exec_ok(s, "DROP TABLE IF EXISTS t");
    exec_ok(s, "CREATE TABLE t (i int, vb varbinary(16))");
    exec_ok(
        s,
        "INSERT INTO t VALUES (1, '123456789'), (2, 'abc'), (3, x'00')",
    );
}

/// Each statement over both protocols, on a fresh table, then `after`.
fn check(s: &mut TcpStream, cases: &[(&str, &str, usize)], after: Option<&str>) {
    for (sql, want, warned) in cases {
        let sql = sql.replace("X9", X9);
        for prepare in [false, true] {
            setup(s);
            let got = if prepare {
                prepared(s, &sql)
            } else {
                text(s, &sql)
            };
            let seen = warnings(s);
            let got = match (got, after) {
                (Got::Done, Some(after)) => shown(&query_rows(s, after)),
                (Got::Rows(rows), _) => shown(&rows),
                (other, _) => format!("{other:?}"),
            };
            assert_eq!(got, *want, "{sql} prepared={prepare}");
            assert_eq!(seen, x9(*warned), "{sql} prepared={prepare}");
        }
    }
}

#[test]
fn a_literal_reads_as_its_bytes_over_both_protocols() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "hex_truth");
    exec_ok(&mut s, "SET sql_mode = ''");
    check(
        &mut s,
        &[
            (
                "SELECT i, x'41' IS TRUE FROM t ORDER BY i",
                "1,1|2,1|3,1",
                0,
            ),
            (
                "SELECT i, x'00' IS TRUE FROM t ORDER BY i",
                "1,0|2,0|3,0",
                0,
            ),
            ("SELECT i, b'1' IS TRUE FROM t ORDER BY i", "1,1|2,1|3,1", 0),
            ("SELECT i, NOT x'00' FROM t ORDER BY i", "1,1|2,1|3,1", 0),
            (
                "SELECT i, IF(b'0', 1, 0) FROM t ORDER BY i",
                "1,0|2,0|3,0",
                0,
            ),
            ("SELECT i, 1 XOR X9 FROM t ORDER BY i", "1,1|2,1|3,1", 1),
            ("SELECT i, X9 IS TRUE FROM t ORDER BY i", "1,0|2,0|3,0", 1),
            ("SELECT X9 IS TRUE, X9 IS TRUE FROM t", "0,0|0,0|0,0", 2),
            ("SELECT X9 IS TRUE FROM t WHERE i > 100", "", 0),
            ("SELECT IF(X9, 1, 0) FROM t", "0|0|0", 3),
            ("SELECT CASE WHEN X9 THEN 1 ELSE 0 END FROM t", "0|0|0", 3),
            ("SELECT IF(NOT X9, 1, 0) FROM t", "1|1|1", 1),
            ("SELECT sum(X9 IS TRUE) FROM t", "0", 1),
            ("SELECT sum(IF(X9, 1, 0)) FROM t", "0", 3),
            ("SELECT count(NOT X9 OR NULL) FROM t", "3", 1),
            ("SELECT i FROM t ORDER BY X9 IS TRUE, i", "1|2|3", 0),
            ("SELECT i FROM t ORDER BY IF(X9, i, -i)", "3|2|1", 3),
        ],
        None,
    );
    let after = Some("SELECT i FROM t ORDER BY i");
    check(
        &mut s,
        &[
            ("UPDATE t SET i = i + (X9 IS TRUE)", "1|2|3", 1),
            ("UPDATE t SET i = IF(X9, i, i)", "1|2|3", 3),
            ("UPDATE t SET i = (1 OR X9) * i", "1|2|3", 0),
            ("UPDATE t SET i = i * 10 + (x'00' IS TRUE)", "10|20|30", 0),
        ],
        after,
    );
    check(
        &mut s,
        &[
            ("SET @v = (x'00' IS TRUE)", "0", 0),
            ("SET @v = (X9 IS TRUE)", "0", 1),
            ("SET @v = NOT X9", "1", 1),
        ],
        Some("SELECT @v"),
    );
}

#[test]
fn a_strict_write_reading_a_wide_literal_fails_over_both_protocols() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "hex_truth_strict");
    exec_ok(&mut s, "SET sql_mode = 'STRICT_TRANS_TABLES'");
    for sql in [
        "UPDATE t SET i = i + (X9 IS TRUE)",
        "UPDATE t SET i = IF(X9, i, i)",
    ] {
        let sql = sql.replace("X9", X9);
        for prepare in [false, true] {
            setup(&mut s);
            let got = if prepare {
                prepared(&mut s, &sql)
            } else {
                text(&mut s, &sql)
            };
            assert_eq!(got, Got::Failed(1292), "{sql} prepared={prepare}");
            assert_eq!(
                shown(&query_rows(&mut s, "SELECT i FROM t ORDER BY i")),
                "1|2|3",
                "{sql}"
            );
        }
    }
    setup(&mut s);
    let sql = format!("UPDATE t SET i = (1 OR {X9}) * i");
    assert_eq!(text(&mut s, &sql), Got::Done);
    assert_eq!(prepared(&mut s, &sql), Got::Done);
}

/// Every byte under `dir`, its files read in turn.
pub(crate) fn all_bytes(dir: &std::path::Path) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(all_bytes(&path));
        } else {
            out.extend(std::fs::read(&path).unwrap());
        }
    }
    out
}

/// A write that read a wide literal replays from the log as it ran, over
/// both protocols, a bound parameter included.
#[test]
fn a_write_reading_a_wide_literal_replays_after_a_crash() {
    let dir = crate::e2e_table_locks_920::unique_dir();
    let spawn = || {
        let (raw, addrs) = crate::common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .with_mysqlwire()
            .spawn();
        (crate::common::ChildGuard(raw), addrs)
    };
    let (mut guard, addrs) = spawn();
    let mut s = auth_open_mode_with_db(&addrs.mysqlwire.clone().expect("mysql"), "app");
    exec_ok(&mut s, "SET sql_mode = ''");
    setup(&mut s);
    let sql = format!("UPDATE t SET i = i + (NOT {X9}) * 10");
    assert_eq!(text(&mut s, &sql), Got::Done);
    assert_eq!(prepared(&mut s, &sql), Got::Done);
    let bound = format!("UPDATE t SET i = i + (NOT {X9}) * ? WHERE i > 0");
    let mut prepare = vec![0x16];
    prepare.extend_from_slice(bound.as_bytes());
    write_packet(&mut s, 0, &prepare);
    let (_, ok) = read_packet(&mut s);
    assert_eq!(ok[0], 0, "{}", String::from_utf8_lossy(&ok));
    read_packet(&mut s);
    read_columns_eof(&mut s);
    let mut execute = vec![0x17];
    execute.extend_from_slice(&ok[1..5]);
    execute.extend_from_slice(&[0, 1, 0, 0, 0, 0, 1, 0x08, 0]);
    execute.extend_from_slice(&100i64.to_le_bytes());
    write_packet(&mut s, 0, &execute);
    let (_, done) = read_packet(&mut s);
    assert_eq!(done[0], 0, "{}", String::from_utf8_lossy(&done));
    assert_eq!(x9(1), warnings(&mut s));
    let want = "121|122|123";
    assert_eq!(
        shown(&query_rows(&mut s, "SELECT i FROM t ORDER BY i")),
        want
    );
    let _ = guard.0.kill();
    let _ = guard.0.wait();
    let logged = all_bytes(&dir);
    let marked = logged.windows(4).any(|w| w == b"hex:");
    assert!(!marked, "a literal's mark reached the log");
    let (_guard, addrs) = spawn();
    let mut s = auth_open_mode_with_db(&addrs.mysqlwire.clone().expect("mysql"), "app");
    assert_eq!(
        shown(&query_rows(&mut s, "SELECT i FROM t ORDER BY i")),
        want
    );
}

fn distinct_hex_join_sources(s: &mut TcpStream) {
    for sql in [
        "CREATE TABLE t (i int)",
        "CREATE TABLE u (j int)",
        "CREATE TABLE v (i int)",
        "INSERT INTO t VALUES (0), (1), (2)",
        "INSERT INTO u VALUES (0), (1), (2)",
        "INSERT INTO v VALUES (0), (1), (2)",
    ] {
        exec_ok(s, sql);
    }
}

#[test]
fn distinct_join_shares_wide_literals_in_bound_sort_items() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "distinct_hex_join");
    distinct_hex_join_sources(&mut s);
    let from = "FROM t JOIN u ON t.i = u.j";
    for (select, order, warned) in [
        ("(t.i > 1 OR 0x00)", "(i > 1 OR 0x00)", 0),
        ("(t.i > 1 OR X9)", "(i > 1 OR X9)", 1),
        ("(t.i > 1 OR X9)", "(t.i > 1 OR X9)", 1),
        (
            "CAST(t.i > 1 OR X9 AS CHAR) COLLATE utf8mb4_bin",
            "CAST(i > 1 OR X9 AS CHAR) COLLATE utf8mb4_bin",
            1,
        ),
    ] {
        let sql =
            format!("SELECT DISTINCT {select} AS p {from} ORDER BY {order}").replace("X9", X9);
        for execute in [text, prepared] {
            let Got::Rows(rows) = execute(&mut s, &sql) else {
                panic!("{sql}");
            };
            assert_eq!(shown(&rows), "0|1", "{sql}");
            assert_eq!(warnings(&mut s), x9(warned), "{sql}");
        }
    }
}

#[test]
fn distinct_join_checks_columns_and_collations_before_sharing_wide_literals() {
    use crate::e2e_mysqlwire_stmt::send_prepare;

    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "distinct_hex_join");
    distinct_hex_join_sources(&mut s);
    let from = "FROM t JOIN u ON t.i = u.j";
    for (select, order, from, code, message) in [
        (
            "(t.i > 1 OR X9)",
            "(u.j > 1 OR X9)",
            from,
            3065,
            "references column 'distinct_hex_join.u.j'",
        ),
        (
            "(t.i > 1 OR X9)",
            "(abs(i) > 1 OR X9)",
            "FROM t JOIN v ON t.i = v.i",
            1052,
            "Column 'i' in order clause is ambiguous",
        ),
        (
            "CAST(t.i > 1 OR X9 AS CHAR) COLLATE utf8mb4_bin",
            "CAST(i > 1 OR X9 AS CHAR) COLLATE utf8mb4_0900_ai_ci",
            from,
            3065,
            "references column 'distinct_hex_join.t.i'",
        ),
        (
            "CAST(t.i > 1 OR X9 AS CHAR)",
            "CAST(i > 1 OR X9 AS CHAR) COLLATE utf8mb4_bin",
            from,
            3065,
            "references column 'distinct_hex_join.t.i'",
        ),
        (
            "(t.i > 1 OR X9)",
            "1 + (i > 1 OR X9)",
            from,
            3065,
            "references column 'distinct_hex_join.t.i'",
        ),
    ] {
        let sql =
            format!("SELECT DISTINCT {select} AS p {from} ORDER BY {order}").replace("X9", X9);
        for send in [send_query, send_prepare] {
            send(&mut s, &sql);
            let (_, response) = read_packet(&mut s);
            assert_eq!(response[0], 0xff, "{sql}");
            let (errno, _, diagnostic) = err_parts(&response);
            assert_eq!(errno, code, "{sql}: {diagnostic}");
            assert!(diagnostic.contains(message), "{sql}: {diagnostic}");
        }
    }
}
