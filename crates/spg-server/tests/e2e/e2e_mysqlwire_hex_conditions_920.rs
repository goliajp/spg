use std::net::TcpStream;

use crate::e2e_mysqlwire_column_meta_920::parse_def;
use crate::e2e_mysqlwire_hex_truth_920::{binary_row, shown};
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, err_parts, exec_ok, is_result_eof, query_rows, read_columns_eof,
    read_lenenc, read_packet, read_rows, send_query, spawn, write_packet,
};
use crate::e2e_mysqlwire_stmt::send_prepare;

mod order;

const X9: &str = "0x010203040506070809";

#[derive(Debug, PartialEq)]
enum ResultSet {
    Rows(String),
    Done,
    Error(u16),
}

fn result(s: &mut TcpStream, binary: bool) -> ResultSet {
    let (_, first) = read_packet(s);
    match first[0] {
        0xff => ResultSet::Error(err_parts(&first).0),
        0 => ResultSet::Done,
        _ if !binary => ResultSet::Rows(shown(&read_rows(s, &first))),
        _ => {
            let (count, _) = read_lenenc(&first, 0);
            let types: Vec<_> = (0..count)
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
            ResultSet::Rows(shown(&rows))
        }
    }
}

fn prepare(s: &mut TcpStream, sql: &str) -> Result<(u32, u16, u16, u16), u16> {
    send_prepare(s, sql);
    let (_, first) = read_packet(s);
    if first[0] == 0xff {
        return Err(err_parts(&first).0);
    }
    assert_eq!(first[0], 0, "{sql}");
    let id = u32::from_le_bytes(first[1..5].try_into().unwrap());
    let cols = u16::from_le_bytes(first[5..7].try_into().unwrap());
    let params = u16::from_le_bytes(first[7..9].try_into().unwrap());
    let warnings = u16::from_le_bytes(first[10..12].try_into().unwrap());
    for n in [params, cols] {
        if n != 0 {
            for _ in 0..n {
                read_packet(s);
            }
            read_columns_eof(s);
        }
    }
    Ok((id, cols, params, warnings))
}

fn execute(s: &mut TcpStream, id: u32, param: Option<i64>) -> ResultSet {
    let mut packet = vec![0x17];
    packet.extend_from_slice(&id.to_le_bytes());
    packet.extend_from_slice(&[0, 1, 0, 0, 0]);
    if let Some(value) = param {
        packet.extend_from_slice(&[0, 1, 0x08, 0]);
        packet.extend_from_slice(&value.to_le_bytes());
    }
    write_packet(s, 0, &packet);
    result(s, true)
}

fn conditions(s: &mut TcpStream, want: &[(&str, &str, &str)]) {
    let warnings = query_rows(s, "SHOW WARNINGS");
    assert_eq!(warnings.len(), want.len(), "{warnings:?}");
    for (row, (level, code, message)) in warnings.iter().zip(want) {
        assert_eq!(row[0].as_deref(), Some(*level));
        assert_eq!(row[1].as_deref(), Some(*code));
        assert!(row[2].as_ref().unwrap().contains(message), "{row:?}");
    }
}

type Diagnostic<'a> = (&'a str, &'a str, &'a str);
const WIDE: Diagnostic<'static> = ("Warning", "1292", "Truncated incorrect BINARY value");
const STRICT: Diagnostic<'static> = ("Error", "1292", "Truncated incorrect BINARY value");
const FIELD: Diagnostic<'static> = ("Error", "1054", "'nocol' in 'field list'");
const WHERE: Diagnostic<'static> = ("Error", "1054", "'nocol' in 'where clause'");
const MISSING: Diagnostic<'static> = (
    "Error",
    "1146",
    "Table 'hex_conditions.nosuch' doesn't exist",
);

fn setup(s: &mut TcpStream) {
    for sql in [
        "CREATE TABLE t (i int)",
        "CREATE TABLE e (i int)",
        "CREATE TABLE u (i int)",
        "INSERT INTO t VALUES (1), (2), (3)",
        "INSERT INTO u VALUES (1), (2)",
    ] {
        exec_ok(s, sql);
    }
}

#[test]
fn condition_diagnostics_follow_reference_and_operand_order() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "hex_conditions");
    setup(&mut s);
    for strict in [false, true] {
        exec_ok(
            &mut s,
            if strict {
                "SET sql_mode = 'STRICT_TRANS_TABLES'"
            } else {
                "SET sql_mode = ''"
            },
        );
        for (sql, code, diagnostics) in [
            ("SELECT i FROM nosuch WHERE NOT X9", 1146, &[MISSING][..]),
            ("SELECT nocol FROM t WHERE NOT X9", 1054, &[FIELD]),
            ("SELECT i FROM t WHERE nocol > 1 AND NOT X9", 1054, &[WHERE]),
            (
                "SELECT i FROM t WHERE NOT X9 AND nocol > 1",
                1054,
                &[WIDE, WHERE],
            ),
            (
                "SELECT i FROM t WHERE i IN (SELECT nocol FROM u WHERE NOT X9)",
                1054,
                &[FIELD],
            ),
            (
                "UPDATE t SET nocol = 1 WHERE NOT X9",
                if strict { 1292 } else { 1054 },
                if strict {
                    &[STRICT][..]
                } else {
                    &[WIDE, FIELD]
                },
            ),
            (
                "EXPLAIN UPDATE t SET i = i + 1 WHERE NOT X9",
                if strict { 1292 } else { 0 },
                if strict { &[STRICT][..] } else { &[WIDE] },
            ),
        ] {
            let sql = sql.replace("X9", X9);
            send_query(&mut s, &sql);
            let got = result(&mut s, false);
            if code == 0 {
                assert!(
                    matches!(got, ResultSet::Rows(ref rows) if !rows.is_empty()),
                    "{sql}: {got:?}"
                );
                assert_eq!(prepare(&mut s, &sql).unwrap().3, diagnostics.len() as u16);
            } else {
                assert_eq!(got, ResultSet::Error(code), "{sql}");
                conditions(&mut s, diagnostics);
                assert_eq!(prepare(&mut s, &sql), Err(code), "{sql}");
            }
            conditions(&mut s, diagnostics);
        }
        assert_eq!(
            shown(&query_rows(&mut s, "SELECT i FROM t ORDER BY i")),
            "1|2|3"
        );
        conditions(&mut s, &[]);
    }
}

#[test]
fn prepared_conditions_warn_once_even_when_an_outer_operand_stops() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "hex_conditions");
    setup(&mut s);
    exec_ok(&mut s, "SET sql_mode = ''");
    for (sql, rows, text_warned, prepared_warned, execute_warned) in [
        ("SELECT i FROM e WHERE NOT X9", "", true, true, false),
        (
            "SELECT i FROM t WHERE NOT X9 AND 1 = 0",
            "",
            true,
            true,
            false,
        ),
        (
            "SELECT i FROM t WHERE 1 = 0 AND NOT X9",
            "",
            false,
            false,
            false,
        ),
        (
            "SELECT i FROM t WHERE 1 = 0 AND i IN (SELECT i FROM u WHERE NOT X9)",
            "",
            true,
            true,
            false,
        ),
        (
            "SELECT i FROM t WHERE i IN (SELECT i FROM u WHERE NOT X9) AND 1 = 0",
            "",
            true,
            true,
            false,
        ),
        (
            "SELECT NOT X9 AND 1 = 0 FROM t ORDER BY i",
            "0|0|0",
            true,
            false,
            true,
        ),
        ("SELECT NOT X9 AND 1 = 0 FROM e", "", false, false, false),
    ] {
        let sql = sql.replace("X9", X9);
        send_query(&mut s, &sql);
        assert_eq!(result(&mut s, false), ResultSet::Rows(rows.into()), "{sql}");
        conditions(&mut s, if text_warned { &[WIDE] } else { &[] });
        let (id, _, _, warnings) = prepare(&mut s, &sql).unwrap();
        assert_eq!(warnings, u16::from(prepared_warned), "{sql}");
        conditions(&mut s, if prepared_warned { &[WIDE] } else { &[] });
        for _ in 0..2 {
            assert_eq!(
                execute(&mut s, id, None),
                ResultSet::Rows(rows.into()),
                "{sql}"
            );
            conditions(&mut s, if execute_warned { &[WIDE] } else { &[] });
        }
    }
}

#[test]
fn a_bigint_binding_reads_a_constant_if_even_over_an_empty_table() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "hex_conditions");
    setup(&mut s);
    let sql = format!("SELECT i FROM e WHERE IF({X9}, 1, ?) ORDER BY i");
    let (id, cols, params, warned) = prepare(&mut s, &sql).unwrap();
    assert_eq!((cols, params, warned), (1, 1, 0));
    conditions(&mut s, &[]);
    for _ in 0..2 {
        assert_eq!(execute(&mut s, id, Some(1)), ResultSet::Rows(String::new()));
        conditions(&mut s, &[WIDE]);
    }

    exec_ok(&mut s, "SET sql_mode = 'STRICT_TRANS_TABLES'");
    for (table, prefix) in [("e", ""), ("t", "i > 100 AND ")] {
        let sql = format!("UPDATE {table} SET i = i + 1 WHERE {prefix}(NOT {X9}) = ?");
        let (id, _, params, warned) = prepare(&mut s, &sql).unwrap();
        assert_eq!((params, warned), (1, 0));
        conditions(&mut s, &[]);
        for _ in 0..2 {
            assert_eq!(
                execute(&mut s, id, Some(1)),
                ResultSet::Error(1292),
                "{sql}"
            );
            conditions(&mut s, &[STRICT]);
        }
    }
    assert_eq!(
        shown(&query_rows(&mut s, "SELECT i FROM t ORDER BY i")),
        "1|2|3"
    );
    conditions(&mut s, &[]);
}

#[test]
fn binary_prepare_reads_inside_a_temporary_table_transaction() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "hex_conditions");
    exec_ok(&mut s, "BEGIN");
    send_query(&mut s, "CREATE TEMPORARY TABLE loc (i int)");
    let (_, created) = read_packet(&mut s);
    assert_eq!(created[0], 0);
    let (_, affected) = read_lenenc(&created, 1);
    let (_, insert_id) = read_lenenc(&created, 1 + affected);
    let flags = 1 + affected + insert_id;
    assert_ne!(
        u16::from_le_bytes(created[flags..flags + 2].try_into().unwrap()) & 1,
        0
    );
    exec_ok(&mut s, "INSERT INTO loc VALUES (1)");
    let sql = format!("SELECT i FROM loc WHERE i >= ? AND NOT {X9}");
    let (id, cols, params, warned) = prepare(&mut s, &sql).unwrap();
    assert_eq!((cols, params, warned), (1, 1, 1));
    conditions(&mut s, &[WIDE]);
    assert_eq!(execute(&mut s, id, Some(1)), ResultSet::Rows("1".into()));
    conditions(&mut s, &[]);
    exec_ok(&mut s, "ROLLBACK");
    send_query(&mut s, "SELECT i FROM loc");
    assert_eq!(result(&mut s, false), ResultSet::Error(1146));

    exec_ok(&mut s, "BEGIN");
    exec_ok(&mut s, "CREATE TEMPORARY TABLE narrow (i int)");
    exec_ok(&mut s, "INSERT INTO narrow VALUES (1)");
    let (narrow, cols, _, warned) = prepare(&mut s, "SELECT i FROM narrow WHERE NOT 0x00").unwrap();
    assert_eq!((cols, warned), (1, 0));
    assert_eq!(execute(&mut s, narrow, None), ResultSet::Rows("1".into()));
    exec_ok(&mut s, "ROLLBACK");
    send_query(&mut s, "SELECT i FROM narrow");
    assert_eq!(result(&mut s, false), ResultSet::Error(1146));

    exec_ok(&mut s, "CREATE TABLE saved (i int)");
    exec_ok(&mut s, "BEGIN");
    exec_ok(&mut s, "INSERT INTO saved VALUES (2)");
    let sql = format!("SELECT i FROM saved WHERE i >= ? AND NOT {X9}");
    let (id, _, _, warned) = prepare(&mut s, &sql).unwrap();
    assert_eq!(warned, 1);
    assert_eq!(execute(&mut s, id, Some(1)), ResultSet::Rows("2".into()));
    exec_ok(&mut s, "ROLLBACK");
    assert_eq!(execute(&mut s, id, Some(1)), ResultSet::Rows(String::new()));
    conditions(&mut s, &[]);
    let (_, _, _, warned) = prepare(&mut s, &sql).unwrap();
    assert_eq!(warned, 1);
    conditions(&mut s, &[WIDE]);
}

#[test]
fn wal_uses_the_condition_settled_before_a_strict_mode_change() {
    use crate::common::{ChildGuard, ServerBuilder, wal_log_bytes};
    use crate::e2e_table_locks_920::unique_dir;

    let dir = unique_dir();
    let db = dir.join("d.spgdb");
    let wal = dir.join("d.wal");
    let start = || {
        let (guard, addresses) = ServerBuilder::new()
            .arg_path(&db)
            .arg("-")
            .arg_path(&wal)
            .with_mysqlwire()
            .spawn();
        (ChildGuard(guard), addresses.mysqlwire.unwrap())
    };
    let (mut server, addr) = start();
    let mut s = auth_open_mode_with_db(&addr, "hex_conditions");
    exec_ok(&mut s, "CREATE TABLE t (i int)");
    exec_ok(&mut s, "INSERT INTO t VALUES (1), (2), (3)");
    exec_ok(&mut s, "SET sql_mode = ''");
    let sql = format!("UPDATE t SET i = i + 1 WHERE NOT {X9}");
    let (id, _, _, warned) = prepare(&mut s, &sql).unwrap();
    assert_eq!(warned, 1);
    conditions(&mut s, &[WIDE]);
    exec_ok(&mut s, "SET sql_mode = 'STRICT_TRANS_TABLES'");
    assert_eq!(execute(&mut s, id, None), ResultSet::Done);
    conditions(&mut s, &[]);
    assert_eq!(
        shown(&query_rows(&mut s, "SELECT i FROM t ORDER BY i")),
        "2|3|4"
    );

    let bytes = wal_log_bytes(&wal);
    let log = String::from_utf8_lossy(&bytes);
    assert!(log.contains("UPDATE"), "{log:?}");
    assert!(!log.contains("010203040506070809"), "{log:?}");
    assert!(!log.contains("hex:"), "{log:?}");
    server.0.kill().unwrap();
    server.0.wait().unwrap();

    let (_server, addr) = start();
    let mut s = auth_open_mode_with_db(&addr, "hex_conditions");
    assert_eq!(
        shown(&query_rows(&mut s, "SELECT i FROM t ORDER BY i")),
        "2|3|4"
    );
}
